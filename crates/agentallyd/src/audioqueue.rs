//! Microphone capture on macOS: an AudioQueue on a named input device (or the
//! system default input),
//! converted by the system to 16 kHz mono signed 16-bit.
//!
//! Needs the Microphone permission. Without it macOS delivers silence, which
//! the level check in `voice.rs` reports as a recording that is too quiet.

use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr::{null, null_mut};
use std::sync::Mutex;

type Ref = *const c_void;
type Status = i32;

#[repr(C)]
struct StreamFormat {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

#[repr(C)]
struct QueueBuffer {
    capacity: u32,
    data: *mut c_void,
    size: u32,
    user: *mut c_void,
    packet_capacity: u32,
    packets: *const c_void,
    packet_count: u32,
}

#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

type Callback =
    extern "C" fn(*mut c_void, Ref, *mut QueueBuffer, *const c_void, u32, *const c_void);

#[link(name = "AudioToolbox", kind = "framework")]
extern "C" {
    fn AudioQueueNewInput(
        format: *const StreamFormat,
        callback: Callback,
        user: *mut c_void,
        run_loop: Ref,
        mode: Ref,
        flags: u32,
        out: *mut Ref,
    ) -> Status;
    fn AudioQueueSetProperty(queue: Ref, id: u32, data: *const c_void, size: u32) -> Status;
    fn AudioQueueAllocateBuffer(queue: Ref, size: u32, out: *mut *mut QueueBuffer) -> Status;
    fn AudioQueueEnqueueBuffer(
        queue: Ref,
        buffer: *mut QueueBuffer,
        n: u32,
        packets: *const c_void,
    ) -> Status;
    fn AudioQueueStart(queue: Ref, when: *const c_void) -> Status;
    fn AudioQueueStop(queue: Ref, immediate: u8) -> Status;
    fn AudioQueueDispose(queue: Ref, immediate: u8) -> Status;
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> Status;
    fn AudioObjectGetPropertyData(
        object: u32,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> Status;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: Ref);
    fn CFStringCreateWithCString(allocator: Ref, s: *const c_char, encoding: u32) -> Ref;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: isize, encoding: u32) -> u8;
}

const fn four(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

const SYSTEM_OBJECT: u32 = 1;
const UTF8: u32 = 0x0800_0100;
const GLOBAL: u32 = four(b"glob");
const INPUT: u32 = four(b"inpt");
const CURRENT_DEVICE: u32 = four(b"aqcd");
/// Signed integer, packed, native (little) endian.
const PCM_FLAGS: u32 = 0x4 | 0x8;
const BUFFERS: usize = 6;
/// 50 ms per buffer, so little is lost when the queue stops.
const BUFFER_BYTES: u32 = super::voice::RATE / 20 * 2;

struct Shared {
    /// `None` once stopped: late callbacks neither store nor re-enqueue.
    pcm: Mutex<Option<Vec<i16>>>,
}

pub struct Capture {
    queue: Ref,
    shared: Box<Shared>,
}

// SAFETY: AudioQueue functions may be called from any thread; the recorder
// thread is the only caller.
unsafe impl Send for Capture {}

extern "C" fn on_buffer(
    user: *mut c_void,
    queue: Ref,
    buffer: *mut QueueBuffer,
    _start: *const c_void,
    _packets: u32,
    _descriptions: *const c_void,
) {
    // SAFETY: `user` points at the boxed `Shared`, which outlives the queue
    // (`stop` disposes the queue synchronously before dropping the box);
    // `buffer` is one of the queue's buffers holding `size` bytes of i16.
    unsafe {
        let shared = &*(user as *const Shared);
        let mut pcm = shared.pcm.lock().unwrap();
        if let Some(pcm) = pcm.as_mut() {
            let b = &*buffer;
            pcm.extend_from_slice(std::slice::from_raw_parts(
                b.data as *const i16,
                b.size as usize / 2,
            ));
            AudioQueueEnqueueBuffer(queue, buffer, 0, null());
        }
    }
}

fn property(object: u32, selector: u32, scope: u32) -> Option<Vec<u8>> {
    let address = PropertyAddress {
        selector,
        scope,
        element: 0,
    };
    let mut size = 0u32;
    // SAFETY: `size` bytes are allocated before the second call fills them.
    unsafe {
        if AudioObjectGetPropertyDataSize(object, &address, 0, null(), &mut size) != 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if AudioObjectGetPropertyData(
            object,
            &address,
            0,
            null(),
            &mut size,
            data.as_mut_ptr().cast(),
        ) != 0
        {
            return None;
        }
        data.truncate(size as usize);
        Some(data)
    }
}

fn string_property(object: u32, selector: u32) -> Option<String> {
    let data = property(object, selector, GLOBAL)?;
    let s = usize::from_ne_bytes(data.try_into().ok()?) as Ref;
    if s.is_null() {
        return None;
    }
    let mut buf = [0 as c_char; 512];
    // SAFETY: the property returns a retained CFString, released once here.
    unsafe {
        let ok = CFStringGetCString(s, buf.as_mut_ptr(), buf.len() as isize, UTF8) != 0;
        CFRelease(s);
        ok.then(|| CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}

/// UID and name of every device with an input stream.
pub fn inputs() -> Vec<(String, String)> {
    let Some(ids) = property(SYSTEM_OBJECT, four(b"dev#"), GLOBAL) else {
        return Vec::new();
    };
    ids.as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_ne_bytes(*b))
        .filter(|id| property(*id, four(b"stm#"), INPUT).is_some_and(|s| !s.is_empty()))
        .filter_map(|id| {
            Some((
                string_property(id, four(b"uid "))?,
                string_property(id, four(b"lnam"))?,
            ))
        })
        .collect()
}

/// UID of the first input whose name or UID contains `wanted`.
fn find_input(wanted: &str) -> Result<String, String> {
    let all = inputs();
    all.iter()
        .find(|(uid, name)| name.contains(wanted) || uid.contains(wanted))
        .map(|(uid, _)| uid.clone())
        .ok_or_else(|| {
            let names: Vec<&str> = all.iter().map(|(_, n)| n.as_str()).collect();
            format!(
                "no microphone matching {wanted:?} (is the receiver plugged in?); inputs: {}",
                names.join(", ")
            )
        })
}

impl Capture {
    /// Start recording from the input whose name or UID contains `source`;
    /// `None` is the system's default input (the queue's own default).
    pub fn start(source: Option<&str>) -> Result<Capture, String> {
        let uid = source
            .map(|s| CString::new(find_input(s)?).map_err(|e| e.to_string()))
            .transpose()?;
        let format = StreamFormat {
            sample_rate: super::voice::RATE.into(),
            format_id: four(b"lpcm"),
            format_flags: PCM_FLAGS,
            bytes_per_packet: 2,
            frames_per_packet: 1,
            bytes_per_frame: 2,
            channels: 1,
            bits: 16,
            reserved: 0,
        };
        let check = |what: &str, status: Status| match status {
            0 => Ok(()),
            s => Err(format!("{what} failed ({s})")),
        };
        let shared = Box::new(Shared {
            pcm: Mutex::new(Some(Vec::new())),
        });
        let user = &*shared as *const Shared as *mut c_void;
        let mut queue: Ref = null();
        // SAFETY: all pointers are valid for the calls; `Capture` disposes the
        // queue on every path once it exists.
        unsafe {
            check(
                "AudioQueueNewInput",
                AudioQueueNewInput(&format, on_buffer, user, null(), null(), 0, &mut queue),
            )?;
            let capture = Capture { queue, shared };
            if let Some(uid) = &uid {
                let cf = CFStringCreateWithCString(null(), uid.as_ptr(), UTF8);
                let set = AudioQueueSetProperty(
                    queue,
                    CURRENT_DEVICE,
                    (&raw const cf).cast(),
                    size_of::<Ref>() as u32,
                );
                CFRelease(cf);
                check("selecting the microphone", set)?;
            }
            for _ in 0..BUFFERS {
                let mut buffer = null_mut();
                check(
                    "AudioQueueAllocateBuffer",
                    AudioQueueAllocateBuffer(queue, BUFFER_BYTES, &mut buffer),
                )?;
                check(
                    "AudioQueueEnqueueBuffer",
                    AudioQueueEnqueueBuffer(queue, buffer, 0, null()),
                )?;
            }
            check("AudioQueueStart", AudioQueueStart(queue, null()))?;
            Ok(capture)
        }
    }

    /// Stop and return what was recorded.
    pub fn finish(self) -> Vec<i16> {
        self.shared.pcm.lock().unwrap().take().unwrap_or_default()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.pcm.lock().unwrap().take();
        // SAFETY: the lock is free, so a callback in progress can return; both
        // calls are synchronous and no callback runs after them.
        unsafe {
            AudioQueueStop(self.queue, 1);
            AudioQueueDispose(self.queue, 1);
        }
    }
}
