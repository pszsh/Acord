seed rust_mangled as cpp_is_imported {
    make cpp_is_imported("_ZNSt3__120__libcpp_atomic_waitEPVKvx") when false
    break cpp_is_imported("_ZN4core9panicking5panic17h0123456789abcdefE") when false
}

seed rust_mangled as legacy_is_rust {
    make legacy_is_rust("_ZN4core9panicking5panic17h0123456789abcdefE") when true
    break legacy_is_rust("_ZN4core9panicking5panic17h0123456789abcdeqE") when true
}
