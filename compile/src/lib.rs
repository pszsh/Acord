mod decomposer;
pub use decomposer::crate_shim;
pub use decomposer::{check_facts, run_cord, CrateLayer, Decomposer, DocumentLayer, ForeignHook, HookAbi, Symbols, LoadedShim, WITHIN_PAGE_REACH};
