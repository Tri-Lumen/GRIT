use crate::{Backend, Error, Protocol, Result, Support};
use grit_types::Image;

const WHY: &str = "no frame sharing on this platform";

pub enum Never {}

impl Backend for Never {
    fn publish(&mut self, _: &Image) -> Result<()> {
        match *self {}
    }
    fn name(&self) -> String {
        match *self {}
    }
}

pub fn support() -> Support {
    Support { available: false, protocol: Protocol::None, detail: WHY.into() }
}

pub fn open(_: &str) -> Result<Never> {
    Err(Error::Unsupported(WHY.into()))
}
