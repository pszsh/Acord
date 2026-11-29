use cranelift_codegen::{CompiledCode, FinalizedMachExceptionHandler};
use gimli::write::{Address, EndianVec, Writer};
use gimli::{DW_EH_PE_omit, DW_EH_PE_uleb128, Encoding, Format, LittleEndian};

pub const EXCEPTION_HANDLER_CLEANUP: u32 = 0;
pub const EXCEPTION_HANDLER_CATCH: u32 = 1;

pub fn exception_table(code: &CompiledCode, address_size: u8) -> Vec<u8> {
    let encoding = Encoding { format: Format::Dwarf32, version: 1, address_size };
    let mut table = GccExceptTable {
        call_sites: CallSiteTable(vec![]),
        actions: ActionTable::new(),
        type_info: TypeInfoTable::new(gimli::DW_EH_PE_udata4),
    };
    let catch_type = table.type_info.add(Address::Constant(0));
    let catch_action = table.actions.add(Action { kind: ActionKind::Catch(catch_type), next_action: None });
    for call_site in code.buffer.call_sites() {
        let start = u64::from(call_site.ret_addr - 1);
        if call_site.exception_handlers.is_empty() {
            table.call_sites.0.push(CallSite { start, length: 1, landing_pad: 0, action_entry: None });
        }
        for &handler in call_site.exception_handlers {
            let FinalizedMachExceptionHandler::Tag(tag, landing_pad) = handler else {
                unreachable!("the fork tags every exception handler")
            };
            let action_entry = match tag.as_u32() {
                EXCEPTION_HANDLER_CLEANUP => None,
                EXCEPTION_HANDLER_CATCH => Some(catch_action),
                other => unreachable!("the fork tags handlers as cleanup or catch, not {other}"),
            };
            table.call_sites.0.push(CallSite { start, length: 1, landing_pad: u64::from(landing_pad), action_entry });
        }
    }
    let mut written = EndianVec::new(LittleEndian);
    table.write(&mut written, encoding).expect("an exception table writes into memory");
    written.into_vec()
}

struct GccExceptTable {
    call_sites: CallSiteTable,
    actions: ActionTable,
    type_info: TypeInfoTable,
}

impl GccExceptTable {
    fn write<W: Writer>(&self, w: &mut W, encoding: Encoding) -> gimli::write::Result<()> {
        w.write_u8(DW_EH_PE_omit.0)?;
        let type_info_padding = if self.type_info.type_info.is_empty() {
            w.write_u8(DW_EH_PE_omit.0)?;
            None
        } else {
            w.write_u8(self.type_info.ttype_encoding.0)?;
            let class_info_offset_field_offset = w.len() as u64;
            let class_info_offset_no_padding = self.call_sites.encoded_size() + self.actions.encoded_size() + self.type_info.encoded_size(encoding);
            let type_info_is_aligned = |type_info_padding: u64| {
                (class_info_offset_field_offset
                    + gimli::leb128::write::uleb128_size(class_info_offset_no_padding + type_info_padding) as u64
                    + self.call_sites.encoded_size()
                    + self.actions.encoded_size()
                    + type_info_padding)
                    .is_multiple_of(4)
            };
            let mut type_info_padding = 0;
            while !type_info_is_aligned(type_info_padding) {
                type_info_padding += 1;
            }
            w.write_uleb128(class_info_offset_no_padding + type_info_padding)?;
            Some(type_info_padding)
        };
        self.call_sites.write(w)?;
        self.actions.write(w)?;
        if let Some(type_info_padding) = type_info_padding {
            for _ in 0..type_info_padding {
                w.write_u8(0)?;
            }
            assert!(w.len().is_multiple_of(4), "type_info must be aligned to 4 bytes");
        } else {
            while !w.len().is_multiple_of(4) {
                w.write_u8(0)?;
            }
        }
        self.type_info.write(w, encoding)?;
        while !w.len().is_multiple_of(4) {
            w.write_u8(0)?;
        }
        Ok(())
    }
}

struct CallSiteTable(Vec<CallSite>);

impl CallSiteTable {
    fn encoded_size(&self) -> u64 {
        let mut len = LenWriter(0);
        self.write(&mut len).expect("counting never fails");
        len.0 as u64
    }

    fn write<W: Writer>(&self, w: &mut W) -> gimli::write::Result<()> {
        let callsite_table_length = self.0.iter().map(|call_site| call_site.encoded_size()).sum();
        w.write_u8(DW_EH_PE_uleb128.0)?;
        w.write_uleb128(callsite_table_length)?;
        for call_site in &self.0 {
            call_site.write(w)?;
        }
        Ok(())
    }
}

struct CallSite {
    start: u64,
    length: u64,
    landing_pad: u64,
    action_entry: Option<ActionOffset>,
}

impl CallSite {
    fn encoded_size(&self) -> u64 {
        let mut len = LenWriter(0);
        self.write(&mut len).expect("counting never fails");
        len.0 as u64
    }

    fn write<W: Writer>(&self, w: &mut W) -> gimli::write::Result<()> {
        w.write_uleb128(self.start)?;
        w.write_uleb128(self.length)?;
        w.write_uleb128(self.landing_pad)?;
        w.write_uleb128(match self.action_entry {
            Some(action_offset) => action_offset.0 + 1,
            None => 0,
        })?;
        Ok(())
    }
}

struct ActionTable {
    actions: Vec<Action>,
    encoded_length: u64,
}

impl ActionTable {
    fn new() -> ActionTable {
        ActionTable { actions: vec![], encoded_length: 0 }
    }

    fn add(&mut self, action: Action) -> ActionOffset {
        let id = ActionOffset(self.encoded_length);
        self.encoded_length += action.encoded_size(self.encoded_length);
        self.actions.push(action);
        id
    }

    fn encoded_size(&self) -> u64 {
        let mut len = LenWriter(0);
        self.write(&mut len).expect("counting never fails");
        len.0 as u64
    }

    fn write<W: Writer>(&self, w: &mut W) -> gimli::write::Result<()> {
        let action_table_start = w.len() as u64;
        for action in &self.actions {
            action.write(w, w.len() as u64 - action_table_start)?;
        }
        Ok(())
    }
}

#[derive(Copy, Clone)]
struct ActionOffset(u64);

struct Action {
    kind: ActionKind,
    next_action: Option<ActionOffset>,
}

impl Action {
    fn encoded_size(&self, action_table_offset: u64) -> u64 {
        let mut len = LenWriter(0);
        self.write(&mut len, action_table_offset).expect("counting never fails");
        len.0 as u64
    }

    fn write<W: Writer>(&self, w: &mut W, action_table_offset: u64) -> gimli::write::Result<()> {
        let ttype_index = match self.kind {
            ActionKind::Catch(type_info_id) => type_info_id.0 as i64 + 1,
        };
        w.write_sleb128(ttype_index)?;
        let action_offset_field_offset = action_table_offset + gimli::leb128::write::sleb128_size(ttype_index) as u64;
        w.write_sleb128(match self.next_action {
            Some(next_action_offset) => next_action_offset.0 as i64 - action_offset_field_offset as i64,
            None => 0,
        })?;
        Ok(())
    }
}

#[derive(Copy, Clone)]
enum ActionKind {
    Catch(TypeInfoId),
}

struct TypeInfoTable {
    ttype_encoding: gimli::DwEhPe,
    type_info: Vec<Address>,
}

impl TypeInfoTable {
    fn new(ttype_encoding: gimli::DwEhPe) -> TypeInfoTable {
        TypeInfoTable { ttype_encoding, type_info: vec![] }
    }

    fn add(&mut self, type_info: Address) -> TypeInfoId {
        let id = TypeInfoId(self.type_info.len() as u64);
        self.type_info.push(type_info);
        id
    }

    fn encoded_size(&self, encoding: Encoding) -> u64 {
        let mut len = LenWriter(0);
        self.write(&mut len, encoding).expect("counting never fails");
        len.0 as u64
    }

    fn write<W: Writer>(&self, w: &mut W, encoding: Encoding) -> gimli::write::Result<()> {
        for &type_info in self.type_info.iter().rev() {
            w.write_eh_pointer(type_info, self.ttype_encoding, encoding.address_size)?;
        }
        Ok(())
    }
}

#[derive(Copy, Clone)]
struct TypeInfoId(u64);

struct LenWriter(usize);

impl Writer for LenWriter {
    type Endian = LittleEndian;

    fn endian(&self) -> LittleEndian {
        LittleEndian
    }

    fn len(&self) -> usize {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) -> gimli::write::Result<()> {
        self.0 += bytes.len();
        Ok(())
    }

    fn write_at(&mut self, offset: usize, bytes: &[u8]) -> gimli::write::Result<()> {
        assert!(offset + bytes.len() < self.0);
        Ok(())
    }
}
