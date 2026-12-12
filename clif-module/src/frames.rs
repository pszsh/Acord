use cranelift_codegen::CompiledCode;
use cranelift_codegen::isa::TargetIsa;
use cranelift_codegen::isa::unwind::{UnwindInfo, systemv};
use cranelift_module::FuncId;
use gimli::LittleEndian;
use gimli::write::{Address, EhFrame, EndianVec, FrameTable};
use serde::{Deserialize, Serialize};

use crate::except_table::exception_table;

#[derive(Clone, Serialize, Deserialize)]
pub struct Frame {
    unwind: systemv::UnwindInfo,
    except_table: Vec<u8>,
}

impl Frame {
    pub fn of(code: &CompiledCode, isa: &dyn TargetIsa) -> Result<Option<Frame>, String> {
        match code.create_unwind_info(isa).map_err(|e| e.to_string())? {
            Some(UnwindInfo::SystemV(unwind)) => Ok(Some(Frame { unwind, except_table: exception_table(code, isa.pointer_bytes()) })),
            Some(other) => Err(format!("{other:?} is not a frame the system unwinder reads here")),
            None => Ok(None),
        }
    }
}

#[derive(Default)]
pub struct Frames {
    functions: Vec<(FuncId, systemv::UnwindInfo, Vec<u8>)>,
}

impl Frames {
    pub fn add(&mut self, id: FuncId, frame: Frame) {
        self.functions.push((id, frame.unwind, frame.except_table));
    }

    #[allow(clippy::missing_safety_doc)]
    pub unsafe fn register(self, isa: &dyn TargetIsa, personality: *const u8, address_of: impl Fn(FuncId) -> *const u8) -> Result<Registered, String> {
        let mut cie = isa.create_systemv_cie().ok_or("this target has no frame description the system unwinder reads")?;
        cie.fde_address_encoding = gimli::DW_EH_PE_absptr;
        cie.lsda_encoding = Some(gimli::DW_EH_PE_absptr);
        cie.personality = Some((gimli::DW_EH_PE_absptr, Address::Constant(personality as u64)));
        let mut table = FrameTable::default();
        let cie = table.add_cie(cie);
        let mut except_tables = Vec::with_capacity(self.functions.len());
        for (id, info, except_table) in self.functions {
            let except_table = except_table.into_boxed_slice();
            let mut fde = info.to_fde(Address::Constant(address_of(id) as u64));
            fde.lsda = Some(Address::Constant(except_table.as_ptr() as u64));
            table.add_fde(cie, fde);
            except_tables.push(except_table);
        }
        let mut eh_frame = EhFrame(EndianVec::new(LittleEndian));
        table.write_eh_frame(&mut eh_frame).map_err(|e| e.to_string())?;
        let mut bytes = eh_frame.0.into_vec();
        bytes.extend([0, 0, 0, 0]);
        let registered = Registered { entries: entries(&bytes), eh_frame: bytes.into_boxed_slice(), _except_tables: except_tables };
        for &entry in &registered.entries {
            unsafe { __register_frame(registered.eh_frame.as_ptr().add(entry)) };
        }
        Ok(registered)
    }
}

pub struct Registered {
    entries: Vec<usize>,
    eh_frame: Box<[u8]>,
    _except_tables: Vec<Box<[u8]>>,
}

impl Drop for Registered {
    fn drop(&mut self) {
        for &entry in &self.entries {
            unsafe { __deregister_frame(self.eh_frame.as_ptr().add(entry)) };
        }
    }
}

#[cfg(target_os = "macos")]
fn entries(eh_frame: &[u8]) -> Vec<usize> {
    let mut entries = Vec::new();
    let mut at = 0;
    while at + 4 <= eh_frame.len() {
        let length = u32::from_le_bytes(eh_frame[at..at + 4].try_into().expect("four bytes")) as usize;
        if length == 0 {
            break;
        }
        if at != 0 {
            entries.push(at);
        }
        at += length + 4;
    }
    entries
}

#[cfg(not(target_os = "macos"))]
fn entries(eh_frame: &[u8]) -> Vec<usize> {
    match eh_frame.is_empty() {
        true => Vec::new(),
        false => vec![0],
    }
}

unsafe extern "C" {
    fn __register_frame(fde: *const u8);
    fn __deregister_frame(fde: *const u8);
}
