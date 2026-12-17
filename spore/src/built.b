seed shim_library as built {
    make after(built("cargo", "spore/plots/shim-cdylib"), "spore/") when "libshim_cdylib.dylib"
    break after(built("cargo", "spore/plots/shim-rlib"), "spore/") when "libshim_cdylib.dylib"
}
