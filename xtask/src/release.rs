use crate::chain::{Binaries, Published};

/// the release this clone installs spore and Cordial from
pub const TAG: &str = "0.9.2";

pub const BINARIES: &[Binaries] = &[
    Binaries {
        os: "macos",
        arch: "aarch64",
        spore: Published { name: "spore-0.9.2-macos-aarch64.tar.xz", sha256: "f126fa3896ce751a2059b1862d2446f017a643da5479d677525c15d84fe19f82" },
        cordial: Published { name: "cordial-0.9.2-macos-aarch64.tar.xz", sha256: "782f83bcd6dad61ff8ce3de1384e38c3539f7fd4b41a698168ff0b0393808175" },
    },
    Binaries {
        os: "macos",
        arch: "x86_64",
        spore: Published { name: "spore-0.9.2-macos-x86_64.tar.xz", sha256: "774ba97b26de6a93891c795c4822734f97f64355b3143e1e145d63d05add6b68" },
        cordial: Published { name: "cordial-0.9.2-macos-x86_64.tar.xz", sha256: "04493edabbd03404d499f7335707417367770506e8e9b500530c5c81c2991219" },
    },
    Binaries {
        os: "linux",
        arch: "x86_64",
        spore: Published { name: "spore-0.9.2-linux-x86_64.tar.xz", sha256: "b524e72972ec5a642fa2e69165c8bd1fe5e9c200836e4261a456dc32ae6c9116" },
        cordial: Published { name: "cordial-0.9.2-linux-x86_64.tar.xz", sha256: "cc82ae233012b68808e2c212f597f5dd4e5525302ce534937de513f0a3120003" },
    },
    Binaries {
        os: "linux",
        arch: "aarch64",
        spore: Published { name: "spore-0.9.2-linux-aarch64.tar.xz", sha256: "03786865cbc2d4b396e3e96d08de11880490c90ff1568c5a21e3ae9a8f381846" },
        cordial: Published { name: "cordial-0.9.2-linux-aarch64.tar.xz", sha256: "ee29f47d252c6558eca9bb51fe1a21f169abff6b93a185aab9a50441a51f427d" },
    },
    Binaries {
        os: "windows",
        arch: "x86_64",
        spore: Published { name: "spore-0.9.2-windows-x86_64.tar.gz", sha256: "b9d386f5dd0a86400368fb1c031800a42cbd0d22963fe6cde69f67722849b17b" },
        cordial: Published { name: "cordial-0.9.2-windows-x86_64.tar.gz", sha256: "10b69c469d16c2172d804cf19b653e96abb301bb1d8f3c751dcd2211ce41dbd0" },
    },
];
