//! The status item: marks drawn with AppKit, the menu, and the main loop.

use std::cell::RefCell;
use std::sync::mpsc;

use agentally_api::Request;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol};
use objc2::{
    define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSBezierPath,
    NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSCompositingOperation,
    NSDeviceRGBColorSpace, NSFont, NSFontAttributeName, NSForegroundColorAttributeName,
    NSGraphicsContext, NSImage, NSMenu, NSMenuItem, NSRunningApplication, NSStatusBar,
    NSStatusItem, NSStringDrawing, NSVariableStatusItemLength,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString, NSTimer};

use crate::client;
use crate::view::{self, Mark, Shape, View};

/// Mark size and the gap between marks in the bar, in points.
const MARK: f64 = 15.0;
const GAP: f64 = 3.0;
/// Image height in the bar; the bar centres it.
const HEIGHT: f64 = 18.0;
/// Mark size in the menu.
const MENU_MARK: f64 = 14.0;

/// What a session's menu item brings to the front.
#[derive(Debug, Clone)]
enum Front {
    /// The Orca terminal with this handle.
    Orca(String),
    /// The app with this process ID, and the terminal for its tab.
    App { pid: i32, tty: Option<String> },
}

struct Ivars {
    /// Per menu item, by tag.
    fronts: RefCell<Vec<Option<Front>>>,
    /// The coding agents' ids, by tag in the "Coding agent" submenu.
    agents: RefCell<Vec<&'static str>>,
    /// The delivery modes, by tag in the "Dictation" submenu.
    deliver: RefCell<Vec<&'static str>>,
    /// The device ids (`auto` first), by tag in the "Device" submenu.
    devices: RefCell<Vec<String>>,
    /// The device ids of the "Set up …" items, by tag.
    setups: RefCell<Vec<String>>,
    removes: RefCell<Vec<String>>,
}

/// The app an agent runs in: the nearest of its processes that is a
/// regular app (a terminal, an editor).
fn app_for(pids: &[u32]) -> Option<Retained<NSRunningApplication>> {
    pids.iter().find_map(|&p| {
        NSRunningApplication::runningApplicationWithProcessIdentifier(i32::try_from(p).ok()?)
            .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular)
    })
}

fn bring_to_front(front: Front) {
    match front {
        Front::Orca(handle) => {
            std::thread::spawn(move || {
                let _ = client::request(&Request::OrcaShow { handle });
            });
        }
        Front::App { pid, tty } => {
            let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            else {
                return;
            };
            let script = app
                .bundleIdentifier()
                .zip(tty)
                .and_then(|(b, t)| crate::front::tab_script(&b.to_string(), &t));
            match script {
                Some(s) => {
                    // Picks the tab and activates the app; off the main
                    // thread, as macOS may first ask for permission.
                    std::thread::spawn(move || {
                        let ok = std::process::Command::new("/usr/bin/osascript")
                            .args(["-e", &s])
                            .status()
                            .is_ok_and(|st| st.success());
                        if !ok {
                            eprintln!("osascript could not pick the tab (permission refused?)");
                        }
                    });
                    app.activateWithOptions(NSApplicationActivationOptions::empty());
                }
                None => {
                    app.activateWithOptions(NSApplicationActivationOptions::empty());
                }
            }
        }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; Target has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AgentallyMenuTarget"]
    #[ivars = Ivars]
    struct Target;

    impl Target {
        /// A session's menu item: bring its Orca terminal to the front.
        #[unsafe(method(show:))]
        fn show(&self, sender: &NSMenuItem) {
            let front = usize::try_from(sender.tag())
                .ok()
                .and_then(|i| self.ivars().fronts.borrow().get(i).cloned().flatten());
            if let Some(front) = front {
                bring_to_front(front);
            }
        }

        /// Open the coding agent, asked to help configure agentally.
        #[unsafe(method(configure:))]
        fn configure(&self, _sender: &NSMenuItem) {
            crate::edit::configure();
        }

        /// Open it asked to fix what agentally reports.
        #[unsafe(method(fixConfig:))]
        fn fix_config(&self, _sender: &NSMenuItem) {
            crate::edit::fix();
        }

        /// The settings in words, in Terminal.
        #[unsafe(method(showSettings:))]
        fn show_settings(&self, _sender: &NSMenuItem) {
            crate::edit::show_settings();
        }

        /// Make this coding agent the one "Configure with …" opens.
        #[unsafe(method(chooseAgent:))]
        fn choose_agent(&self, sender: &NSMenuItem) {
            let id = usize::try_from(sender.tag())
                .ok()
                .and_then(|i| self.ivars().agents.borrow().get(i).copied());
            if let Some(id) = id {
                crate::edit::choose(id);
            }
        }

        /// Send dictation there (`agentally voice deliver`).
        #[unsafe(method(deliver:))]
        fn deliver(&self, sender: &NSMenuItem) {
            let mode = usize::try_from(sender.tag())
                .ok()
                .and_then(|i| self.ivars().deliver.borrow().get(i).copied());
            if let Some(mode) = mode {
                crate::edit::deliver(mode);
            }
        }

        /// Back to the config's delivery.
        #[unsafe(method(deliverDefault:))]
        fn deliver_default(&self, _sender: &NSMenuItem) {
            crate::edit::deliver("default");
        }

        /// Make this the active device (`agentally device use`).
        #[unsafe(method(useDevice:))]
        fn use_device(&self, sender: &NSMenuItem) {
            let id = usize::try_from(sender.tag())
                .ok()
                .and_then(|i| self.ivars().devices.borrow().get(i).cloned());
            if let Some(id) = id {
                crate::edit::use_device(&id);
            }
        }

        /// Pair and set up this device (`agentally device setup --window`).
        #[unsafe(method(setUpDevice:))]
        fn set_up_device(&self, sender: &NSMenuItem) {
            let id = usize::try_from(sender.tag())
                .ok()
                .and_then(|i| self.ivars().setups.borrow().get(i).cloned());
            if let Some(id) = id {
                crate::edit::setup_device(&id);
            }
        }

        /// Remove this device (`agentally device remove --window`).
        #[unsafe(method(removeDevice:))]
        fn remove_device(&self, sender: &NSMenuItem) {
            let id = usize::try_from(sender.tag())
                .ok()
                .and_then(|i| self.ivars().removes.borrow().get(i).cloned());
            if let Some(id) = id {
                crate::edit::remove_device(&id);
            }
        }

        /// Hide until the next login; agentally keeps running.
        #[unsafe(method(hide:))]
        fn hide(&self, _sender: &NSMenuItem) {
            std::process::exit(0);
        }

        /// Quit agentally until the next login.
        #[unsafe(method(quit:))]
        fn quit(&self, _sender: &NSMenuItem) {
            crate::edit::quit();
        }
    }

    unsafe impl NSObjectProtocol for Target {}
);

impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            fronts: RefCell::new(vec![]),
            agents: RefCell::new(vec![]),
            deliver: RefCell::new(vec![]),
            devices: RefCell::new(vec![]),
            setups: RefCell::new(vec![]),
            removes: RefCell::new(vec![]),
        });
        unsafe { msg_send![super(this), init] }
    }
}

fn srgb((r, g, b): (u8, u8, u8)) -> Retained<NSColor> {
    let c = |v: u8| f64::from(v) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(r), c(g), c(b), 1.0)
}

/// Where the ID sits inside each shape (fractions of the size, from the
/// top, as in the GNOME extension) and the font size.
fn text_box(shape: Shape) -> (f64, f64) {
    match shape {
        Shape::Triangle => (0.66, 0.56),
        Shape::Diamond => (0.5, 0.56),
        Shape::Square => (0.5, 0.7),
        Shape::Circle | Shape::Ring => (0.5, 0.68),
    }
}

fn path(shape: Shape, r: NSRect) -> Retained<NSBezierPath> {
    let (x, y, m) = (r.origin.x, r.origin.y, r.size.width);
    let p = |px: f64, py: f64| NSPoint::new(x + px * m, y + py * m);
    match shape {
        Shape::Circle => NSBezierPath::bezierPathWithOvalInRect(r),
        Shape::Ring => NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
            p(0.06, 0.06),
            NSSize::new(m * 0.88, m * 0.88),
        )),
        Shape::Square => NSBezierPath::bezierPathWithRect(NSRect::new(
            p(0.08, 0.08),
            NSSize::new(m * 0.84, m * 0.84),
        )),
        Shape::Triangle => {
            let b = NSBezierPath::new();
            b.moveToPoint(p(0.5, 1.0));
            b.lineToPoint(p(1.0, 0.08));
            b.lineToPoint(p(0.0, 0.08));
            b.closePath();
            b
        }
        Shape::Diamond => {
            let b = NSBezierPath::new();
            b.moveToPoint(p(0.5, 1.0));
            b.lineToPoint(p(1.0, 0.5));
            b.lineToPoint(p(0.5, 0.0));
            b.lineToPoint(p(0.0, 0.5));
            b.closePath();
            b
        }
    }
}

/// Draw one mark into the current context: the shape in its colour, the ID
/// cut out of it so the bar shows through.
fn draw_mark(mark: &Mark, r: NSRect) {
    let color = srgb(mark.color);
    let shape = path(mark.shape, r);
    if mark.shape == Shape::Ring {
        color.setStroke();
        shape.setLineWidth(r.size.width * 0.12);
        shape.stroke();
        return;
    }
    color.setFill();
    shape.fill();
    if mark.text.is_empty() {
        return;
    }
    let (from_top, size) = text_box(mark.shape);
    let m = r.size.width;
    let font = NSFont::boldSystemFontOfSize((m * size).round());
    let text = NSString::from_str(&mark.text);
    let black = NSColor::blackColor();
    let attrs = unsafe {
        NSDictionary::<_, AnyObject>::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &[font.as_ref(), black.as_ref()],
        )
    };
    let width = unsafe { text.sizeWithAttributes(Some(&attrs)) }.width;
    // drawAtPoint puts the line's bottom (descender) at y; centre the
    // capitals on the point.
    let cx = r.origin.x + m * 0.5;
    let cy = r.origin.y + m * (1.0 - from_top);
    let at = NSPoint::new(
        cx - width / 2.0,
        cy - font.capHeight() / 2.0 + font.descender(),
    );
    let Some(ctx) = NSGraphicsContext::currentContext() else {
        return;
    };
    ctx.saveGraphicsState();
    ctx.setCompositingOperation(NSCompositingOperation::DestinationOut);
    unsafe { text.drawAtPoint_withAttributes(at, Some(&attrs)) };
    ctx.restoreGraphicsState();
}

/// The bar image: the marks, then "+N" for the rest. Drawn when shown, so
/// it is sharp at any scale.
fn bar_image(marks: &[Mark], more: usize) -> Retained<NSImage> {
    let more = (more > 0).then(|| format!("+{more}"));
    let font = NSFont::boldSystemFontOfSize(11.0);
    let more_width = more.as_ref().map_or(0.0, |t| {
        let attrs = unsafe {
            NSDictionary::<_, AnyObject>::from_slices(&[NSFontAttributeName], &[font.as_ref()])
        };
        unsafe { NSString::from_str(t).sizeWithAttributes(Some(&attrs)) }.width + GAP
    });
    let n = marks.len() as f64;
    let size = NSSize::new(n * MARK + (n - 1.0).max(0.0) * GAP + more_width, HEIGHT);
    let marks = marks.to_vec();
    let draw = RcBlock::new(move |_r: NSRect| -> Bool {
        let y = ((HEIGHT - MARK) / 2.0).round();
        let mut x = 0.0;
        for m in &marks {
            draw_mark(m, NSRect::new(NSPoint::new(x, y), NSSize::new(MARK, MARK)));
            x += MARK + GAP;
        }
        if let Some(t) = &more {
            let font = NSFont::boldSystemFontOfSize(11.0);
            let label = NSColor::labelColor();
            let attrs = unsafe {
                NSDictionary::<_, AnyObject>::from_slices(
                    &[NSFontAttributeName, NSForegroundColorAttributeName],
                    &[font.as_ref(), label.as_ref()],
                )
            };
            let at = NSPoint::new(x, HEIGHT / 2.0 - font.capHeight() / 2.0 + font.descender());
            unsafe { NSString::from_str(t).drawAtPoint_withAttributes(at, Some(&attrs)) };
        }
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(size, false, &draw);
    image.setTemplate(false);
    image
}

/// One mark at menu size.
fn mark_image(mark: &Mark) -> Retained<NSImage> {
    let mark = mark.clone();
    let draw = RcBlock::new(move |r: NSRect| -> Bool {
        draw_mark(&mark, r);
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(
        NSSize::new(MENU_MARK, MENU_MARK),
        false,
        &draw,
    );
    image.setTemplate(false);
    image
}

/// macOS 27 hides menu item images unless the item asks for them
/// (`preferredImageVisibility = .visible`, not yet in objc2-app-kit).
fn show_image(item: &NSMenuItem) {
    if item.respondsToSelector(sel!(setPreferredImageVisibility:)) {
        // NSMenuItemImageVisibilityVisible
        let () = unsafe { msg_send![item, setPreferredImageVisibility: 1isize] };
    }
}

fn action_item(
    mtm: MainThreadMarker,
    target: &Target,
    title: &str,
    action: objc2::runtime::Sel,
) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(title));
    unsafe {
        item.setTarget(Some(target));
        item.setAction(Some(action));
    }
    item
}

fn text_item(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(title));
    item.setEnabled(false);
    item
}

/// Show a view in the status item and rebuild the menu.
fn apply(item: &NSStatusItem, menu: &NSMenu, target: &Target, v: &View, mtm: MainThreadMarker) {
    let accessible = NSString::from_str(&v.accessible);
    if let Some(button) = item.button(mtm) {
        let image = bar_image(&v.marks, v.more);
        image.setAccessibilityDescription(Some(&accessible));
        button.setImage(Some(&image));
        button.setToolTip(Some(&accessible));
    }

    menu.removeAllItems();
    menu.addItem(&text_item(mtm, &v.header));
    if let Some(s) = &v.summary {
        menu.addItem(&text_item(mtm, s));
    }
    for p in &v.problems {
        menu.addItem(&text_item(mtm, p));
    }
    if !v.problems.is_empty() {
        if let Some(fix) = view::fix_label(v) {
            menu.addItem(&action_item(mtm, target, &fix, sel!(fixConfig:)));
        }
    }
    if !v.items.is_empty() {
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }
    let mut fronts = vec![];
    for (i, it) in v.items.iter().enumerate() {
        let m = NSMenuItem::new(mtm);
        m.setTitle(&NSString::from_str(&it.title));
        m.setImage(Some(&mark_image(&it.mark)));
        show_image(&m);
        m.setTag(i as isize);
        let front = match &it.orca {
            Some(h) => Some((
                Front::Orca(h.clone()),
                "Show this agent's Orca terminal".to_owned(),
            )),
            None => app_for(&it.pids).map(|a| {
                let name = a
                    .localizedName()
                    .map_or("its app".into(), |n| n.to_string());
                (
                    Front::App {
                        pid: a.processIdentifier(),
                        tty: it.tty.clone(),
                    },
                    format!("Show this agent in {name}"),
                )
            }),
        };
        match &front {
            Some((_, tip)) => {
                unsafe {
                    m.setTarget(Some(target));
                    m.setAction(Some(sel!(show:)));
                }
                m.setToolTip(Some(&NSString::from_str(tip)));
            }
            // No app found: nothing to switch to.
            None => m.setEnabled(false),
        }
        menu.addItem(&m);
        fronts.push(front.map(|(f, _)| f));
    }
    *target.ivars().fronts.borrow_mut() = fronts;
    if v.legend {
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&text_item(
            mtm,
            "●  Claude Code     ■  Codex     ▲  pi     ◆  other",
        ));
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&text_item(mtm, &v.version));
    if let Some(u) = &v.update {
        menu.addItem(&text_item(mtm, u));
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let configure = if v.agents.is_empty() {
        sel!(showSettings:)
    } else {
        sel!(configure:)
    };
    menu.addItem(&action_item(
        mtm,
        target,
        &view::configure_label(v),
        configure,
    ));
    *target.ivars().agents.borrow_mut() = v.agents.iter().map(|a| a.id).collect();
    if v.agents.len() > 1 {
        let sub = NSMenu::new(mtm);
        for (i, a) in v.agents.iter().enumerate() {
            let m = action_item(mtm, target, a.name, sel!(chooseAgent:));
            m.setTag(i as isize);
            if a.picked {
                m.setState(objc2_app_kit::NSControlStateValueOn);
            }
            sub.addItem(&m);
        }
        let holder = NSMenuItem::new(mtm);
        holder.setTitle(&NSString::from_str(view::CODING_AGENT));
        holder.setSubmenu(Some(&sub));
        menu.addItem(&holder);
    }
    if let Some(d) = &v.dictation {
        *target.ivars().deliver.borrow_mut() = d.options.iter().map(|(_, m)| *m).collect();
        let sub = NSMenu::new(mtm);
        for (i, (l, _)) in d.options.iter().enumerate() {
            let m = action_item(mtm, target, l, sel!(deliver:));
            m.setTag(i as isize);
            if d.selected == Some(i) {
                m.setState(objc2_app_kit::NSControlStateValueOn);
            }
            sub.addItem(&m);
        }
        if d.switched {
            sub.addItem(&NSMenuItem::separatorItem(mtm));
            sub.addItem(&action_item(
                mtm,
                target,
                view::DICTATION_DEFAULT,
                sel!(deliverDefault:),
            ));
        }
        let holder = NSMenuItem::new(mtm);
        holder.setTitle(&NSString::from_str(&d.title));
        holder.setSubmenu(Some(&sub));
        menu.addItem(&holder);
    }
    if let Some(d) = &v.devices {
        *target.ivars().devices.borrow_mut() = d.items.iter().map(|i| i.id.clone()).collect();
        let sub = NSMenu::new(mtm);
        // "Automatic" and the device it picked are both marked.
        for (i, it) in d.items.iter().enumerate() {
            let m = action_item(mtm, target, &it.label, sel!(useDevice:));
            m.setTag(i as isize);
            if it.active {
                m.setState(objc2_app_kit::NSControlStateValueOn);
            }
            sub.addItem(&m);
        }
        *target.ivars().setups.borrow_mut() = d.setup.iter().map(|i| i.id.clone()).collect();
        if !d.setup.is_empty() {
            sub.addItem(&NSMenuItem::separatorItem(mtm));
        }
        for (i, it) in d.setup.iter().enumerate() {
            let m = action_item(mtm, target, &it.label, sel!(setUpDevice:));
            m.setTag(i as isize);
            sub.addItem(&m);
        }
        *target.ivars().removes.borrow_mut() = d.remove.iter().map(|i| i.id.clone()).collect();
        if !d.remove.is_empty() {
            sub.addItem(&NSMenuItem::separatorItem(mtm));
        }
        for (i, it) in d.remove.iter().enumerate() {
            let m = action_item(mtm, target, &it.label, sel!(removeDevice:));
            m.setTag(i as isize);
            sub.addItem(&m);
        }
        let holder = NSMenuItem::new(mtm);
        holder.setTitle(&NSString::from_str(view::DEVICE));
        holder.setSubmenu(Some(&sub));
        menu.addItem(&holder);
    }
    if !v.agents.is_empty() {
        menu.addItem(&action_item(
            mtm,
            target,
            view::SHOW_SETTINGS,
            sel!(showSettings:),
        ));
    }
    let hide = NSMenuItem::new(mtm);
    hide.setTitle(&NSString::from_str(view::HIDE));
    unsafe {
        hide.setTarget(Some(target));
        hide.setAction(Some(sel!(hide:)));
    }
    menu.addItem(&hide);
    let quit = NSMenuItem::new(mtm);
    quit.setTitle(&NSString::from_str(view::QUIT));
    unsafe {
        quit.setTarget(Some(target));
        quit.setAction(Some(sel!(quit:)));
    }
    menu.addItem(&quit);
}

/// `--render FILE.png [demo]`: the bar image at 4x as a PNG with a
/// transparent background (for checks and the README), from the running
/// daemon or from example sessions.
fn render(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("usage: agentally-menubar --render FILE.png [demo]");
        return 2;
    };
    let snap = if args.get(1).map(String::as_str) == Some("demo") {
        view::demo()
    } else {
        client::snapshot()
    };
    let v = view::view(&snap);
    let image = bar_image(&v.marks, v.more);
    let size = image.size();
    let scale = 4.0;
    let Some(rep) = (unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            (size.width * scale) as isize,
            (size.height * scale) as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }) else {
        eprintln!("cannot make a bitmap");
        return 1;
    };
    rep.setSize(size);
    let Some(ctx) = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep) else {
        eprintln!("cannot draw into the bitmap");
        return 1;
    };
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    image.drawInRect(NSRect::new(NSPoint::new(0.0, 0.0), size));
    ctx.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();
    let data = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    };
    match data.map(|d| std::fs::write(path, d.to_vec())) {
        Some(Ok(())) => {
            println!("{path}: {}", v.accessible);
            0
        }
        _ => {
            eprintln!("cannot write {path}");
            1
        }
    }
}

pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("agentally-menubar must run on the main thread");
        return 1;
    };
    match args.first().map(String::as_str) {
        Some("--render") => return render(&args[1..]),
        Some("--demo") => {}
        Some("-h" | "--help") => {
            println!(
                "agentally-menubar: the Agentally menu bar indicator (macOS). A mark per agent:\n\
                 shape = which agent, colour = its state, ID inside. Started at login by\n\
                 Agentally.app; `--render FILE.png [demo]` writes the bar as a picture;\n\
                 `--demo` shows made-up agents (for screenshots) instead of the daemon's."
            );
            return 0;
        }
        Some("-V" | "--version") => {
            println!("agentally-menubar {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        _ => {}
    }

    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    item.setMenu(Some(&menu));
    let target = Target::new(mtm);
    if args.first().map(String::as_str) == Some("--demo") {
        // Made-up agents for screenshots; the daemon is not asked.
        apply(&item, &menu, &target, &view::view(&view::demo()), mtm);
        app.run();
        return 0;
    }
    apply(&item, &menu, &target, &view::view(&client::offline()), mtm);

    let (tx, rx) = mpsc::channel();
    crate::edit::on_change(tx.clone());
    std::thread::spawn(move || client::watch(tx));
    let last: RefCell<Option<View>> = RefCell::new(None);
    let tick = RcBlock::new(move |_t| {
        let Some(snap) = rx.try_iter().last() else {
            return;
        };
        let v = view::view(&snap);
        if last.borrow().as_ref() != Some(&v) {
            apply(&item, &menu, &target, &v, mtm);
            *last.borrow_mut() = Some(v);
        }
    });
    let _timer =
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.25, true, &tick) };
    app.run();
    0
}
