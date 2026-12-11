//! Exclusive hold of the receiver's standard interface on macOS.
//!
//! hidapi opens devices with `kIOHIDOptionsTypeSeizeDevice` by default, so the
//! open `InputWatch` on interface 2 already keeps its keystrokes away from
//! other programs; if macOS refuses the seize, the open itself fails and there
//! is no watch. Nothing is left to do here.

pub struct Grab {
    path: String,
}

impl Grab {
    pub fn open(path: &str) -> Result<Grab, String> {
        Ok(Grab {
            path: path.to_owned(),
        })
    }

    pub fn paths(&self) -> Vec<String> {
        vec![format!("{} (seized)", self.path)]
    }

    pub fn drain(&mut self) {}
}
