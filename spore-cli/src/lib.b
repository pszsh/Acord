seed status {
    make status(["build", "--release", "--manifest-path", "spore-cli/plots/roles/Cargo.toml"]) when 0
    break status(["build", "--release", "--manifest-path", "spore-cli/plots/roles-crossed/Cargo.toml"]) when 0
}

seed status as inlines {
    make inlines(["run", "--release", "--manifest-path", "spore-cli/plots/inlined/Cargo.toml"]) when 0
    break inlines(["run", "--release", "--manifest-path", "spore-cli/plots/kept-apart/Cargo.toml"]) when 0
}

seed status as benches {
    make benches(["bench", "--manifest-path", "spore-cli/plots/benched/Cargo.toml"]) when 0
    break benches(["bench", "--manifest-path", "spore-cli/plots/benched-asserting/Cargo.toml"]) when 0
}

seed status as metadata {
    make metadata(["build", "--manifest-path", "spore-cli/plots/reads-itself/Cargo.toml"]) when 0
    break metadata(["run", "--manifest-path", "spore-cli/plots/reads-itself/Cargo.toml"]) when 0
}
