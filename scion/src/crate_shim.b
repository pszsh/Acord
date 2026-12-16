seed shim_library as built {
    make after(built("cargo", "scion/plots/shim-cdylib"), "spore/") when "libshim_cdylib.dylib"
    break after(built("cargo", "scion/plots/shim-rlib"), "spore/") when "libshim_cdylib.dylib"
}
