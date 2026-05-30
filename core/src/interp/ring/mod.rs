mod activation;
mod buf;
pub(crate) mod builtins;

pub use buf::RingBuf;
pub(crate) use activation::source_enables_ring;
