use objc2_core_foundation::CFData;
use objc2_core_text::{CTFontManagerCreateFontDescriptorsFromData, CTFontManagerRegisterFontDescriptors, CTFontManagerScope};

pub fn register() {
    for sfnt in (0..).map_while(acord_viewport::fonts::decoded) {
        let descriptors = unsafe { CTFontManagerCreateFontDescriptorsFromData(&CFData::from_bytes(&sfnt)) };
        unsafe { CTFontManagerRegisterFontDescriptors(&descriptors, CTFontManagerScope::Process, true, None) };
    }
}
