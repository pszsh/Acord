use std::cell::RefCell;
use std::path::PathBuf;

use acord_core::interp::Interpreter;

use crate::loaded_shim::LoadedShim;
use super::foreign::CrateLayer;

#[derive(Clone, PartialEq, Eq)]
struct ShimRef {
    path: PathBuf,
    mangled: Vec<String>,
}

#[derive(Clone, Default)]
pub struct DocumentLayer {
    shim: Option<ShimRef>,
}

struct Prepared {
    shim: ShimRef,
    crate_layer: CrateLayer,
}

thread_local! {
    static PREPARED: RefCell<Option<Prepared>> = const { RefCell::new(None) };
}

impl DocumentLayer {
    pub fn new(shim: Option<&LoadedShim>) -> Self {
        DocumentLayer { shim: shim.map(|s| ShimRef { path: s.path().to_path_buf(), mangled: s.mangled() }) }
    }

    pub fn apply(&self, interp: &mut Interpreter) -> Result<(), String> {
        let Some(shim) = &self.shim else { return Ok(()) };
        PREPARED.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.as_ref().is_none_or(|p| &p.shim != shim) {
                let loaded = LoadedShim::load(&shim.path, &shim.mangled)?;
                *slot = Some(Prepared { shim: shim.clone(), crate_layer: loaded.layer() });
            }
            slot.as_ref().expect("prepared above").crate_layer.apply(interp)
        })
    }
}
