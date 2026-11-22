use std::cell::OnceCell;

use objc2_core_foundation::{CFArray, CFData, CFRetained, CFString};
use objc2_core_text::{kCTFontFamilyNameAttribute, CTFontDescriptor, CTFontManagerCreateFontDescriptorsFromData};

thread_local! {
    static BUNDLED: OnceCell<Vec<(CFRetained<CTFontDescriptor>, u16)>> = const { OnceCell::new() };
}

pub fn face(name: &str, weight: u16) -> CFRetained<CTFontDescriptor> {
    BUNDLED.with(|bundled| {
        bundled
            .get_or_init(described)
            .iter()
            .find(|(descriptor, of)| *of == weight && family_of(descriptor) == name)
            .map(|(descriptor, _)| descriptor.clone())
            .unwrap_or_else(|| panic!("{name} has a bundled face at weight {weight}"))
    })
}

fn described() -> Vec<(CFRetained<CTFontDescriptor>, u16)> {
    (0..)
        .map_while(acord_viewport::fonts::decoded)
        .flat_map(|sfnt| {
            let weight = weight_class(&sfnt);
            let made = unsafe { CTFontManagerCreateFontDescriptorsFromData(&CFData::from_bytes(&sfnt)) };
            let made: CFRetained<CFArray<CTFontDescriptor>> = unsafe { CFRetained::cast_unchecked(made) };
            (0..made.len()).filter_map(|at| made.get(at)).map(|descriptor| (descriptor, weight)).collect::<Vec<_>>()
        })
        .collect()
}

fn weight_class(sfnt: &[u8]) -> u16 {
    let read = |at: usize| u16::from_be_bytes([sfnt[at], sfnt[at + 1]]);
    let tables = read(4) as usize;
    let os2 = (0..tables)
        .map(|i| 12 + i * 16)
        .find(|&record| &sfnt[record..record + 4] == b"OS/2")
        .map(|record| u32::from_be_bytes([sfnt[record + 8], sfnt[record + 9], sfnt[record + 10], sfnt[record + 11]]) as usize)
        .expect("every bundled font has an OS/2 table");
    read(os2 + 4)
}

fn family_of(descriptor: &CTFontDescriptor) -> String {
    unsafe { descriptor.attribute(kCTFontFamilyNameAttribute) }
        .and_then(|name| name.downcast::<CFString>().ok())
        .map(|name| name.to_string())
        .unwrap_or_default()
}
