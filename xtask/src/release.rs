use crate::chain::{Binaries, Published};

/// the spore and Cordial this clone installs, each from the last release that changed it
pub const BINARIES: &[Binaries] = &[
    Binaries {
        os: "macos",
        arch: "aarch64",
        spore: Published { tag: "0.9.1", name: "spore-0.9.1-macos-aarch64.tar.xz", sha256: "3d1416159eed1f5af96c2f11d10a1886eb053c4e624fd70860d29f75002f9530" },
        cordial: Published { tag: "0.9.1", name: "cordial-0.9.1-macos-aarch64.tar.xz", sha256: "23a4beed4b90a14b43ea92f77a3a1b8bb976730b76ccb9706e29f62a847311bf" },
    },
    Binaries {
        os: "macos",
        arch: "x86_64",
        spore: Published { tag: "0.9.1", name: "spore-0.9.1-macos-x86_64.tar.xz", sha256: "c074f7257c8ee85b419c6b20add1bd1c215ce4a4af3f9ebbacdde16c0bcc8c73" },
        cordial: Published { tag: "0.9.1", name: "cordial-0.9.1-macos-x86_64.tar.xz", sha256: "2262fee4a09d6f06078a6900bcfb3dc7126278344da960965dc543e4ff93cd1c" },
    },
    Binaries {
        os: "linux",
        arch: "x86_64",
        spore: Published { tag: "0.9.1", name: "spore-0.9.1-linux-x86_64.tar.xz", sha256: "b4c25d4fff90850a5925ba43b1f2e161908a4e79fb1f6497124666408d125d83" },
        cordial: Published { tag: "0.9.1", name: "cordial-0.9.1-linux-x86_64.tar.xz", sha256: "5b85703e434cafcb3f54f7eed5d9d0d988627790ffee466615287a9999181719" },
    },
    Binaries {
        os: "linux",
        arch: "aarch64",
        spore: Published { tag: "0.9.1", name: "spore-0.9.1-linux-aarch64.tar.xz", sha256: "6ea31074553538b536bf7ae883651c84809a7d2f4c0f21abb72e3eeea3f893fe" },
        cordial: Published { tag: "0.9.1", name: "cordial-0.9.1-linux-aarch64.tar.xz", sha256: "adf7ee9e2997d9377e5d39e521a3988711ea426aad8d4ab2be42cf92036ad4ac" },
    },
    Binaries {
        os: "windows",
        arch: "x86_64",
        spore: Published { tag: "0.9.1", name: "spore-0.9.1-windows-x86_64.tar.gz", sha256: "6435182cbf7f6db08095fffed3839d97bef5cd3878ccac59af7fd4f7e2671f94" },
        cordial: Published { tag: "0.9.1", name: "cordial-0.9.1-windows-x86_64.tar.gz", sha256: "d27db4244989b842230194eb55c4e342cfd138c0ea10b309eacab47c8326086e" },
    },
];
