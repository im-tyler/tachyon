/// Pinned upstream release versions and SHA-256 checksums for `tach update`.
///
/// By default, `tach update` downloads only these exact pinned release assets
/// and verifies every downloaded archive/binary against its hardcoded SHA-256
/// digest before extracting or installing. Pass `--latest` to opt into
/// unpinned upstream releases (still verified against GitHub's asset digest).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolPin {
    pub tool: &'static str,
    pub repo: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub tag: &'static str,
    pub asset: &'static str,
    pub sha256: &'static str,
}

pub const PINS: &[ToolPin] = &[
    // mr-boxington (mbx) v2.7.1
    ToolPin {
        tool: "mbx",
        repo: "jdx/mr-boxington",
        os: "macos",
        arch: "aarch64",
        tag: "v2.7.1",
        asset: "mbx-aarch64-apple-darwin.tar.gz",
        sha256: "417a77cbc04ad9f10eb24821d1a8f0dce092b093880c4b792d82a4248575b460",
    },
    ToolPin {
        tool: "mbx",
        repo: "jdx/mr-boxington",
        os: "linux",
        arch: "x86_64",
        tag: "v2.7.1",
        asset: "mbx-x86_64-unknown-linux-gnu.tar.gz",
        sha256: "9449f751337574165d57aed7d7934ce859d1e5425232c3672f35a84a0cf6009f",
    },
    ToolPin {
        tool: "mbx",
        repo: "jdx/mr-boxington",
        os: "linux",
        arch: "aarch64",
        tag: "v2.7.1",
        asset: "mbx-aarch64-unknown-linux-gnu.tar.gz",
        sha256: "f9c8f7d5ff6e4e42dfff70bbbf4682e96df50f052b9a043e6509524c477eb5a5",
    },
    // Forge v0.3.0
    ToolPin {
        tool: "forge",
        repo: "0xtlt/forge",
        os: "macos",
        arch: "aarch64",
        tag: "v0.3.0",
        asset: "forge-v0.3.0-aarch64-apple-darwin.tar.gz",
        sha256: "f0a09017ce229f696278d63c19e6d25d1ed1023b75352d53e3baacda987d0e09",
    },
    ToolPin {
        tool: "forge",
        repo: "0xtlt/forge",
        os: "linux",
        arch: "x86_64",
        tag: "v0.3.0",
        asset: "forge-v0.3.0-x86_64-unknown-linux-gnu.tar.gz",
        sha256: "e2f921c2a88765954240a2792266e385a6cbb1c0570dd123e7ba763e0b007ceb",
    },
    ToolPin {
        tool: "forge",
        repo: "0xtlt/forge",
        os: "linux",
        arch: "aarch64",
        tag: "v0.3.0",
        asset: "forge-v0.3.0-aarch64-unknown-linux-gnu.tar.gz",
        sha256: "76e9ace42aec461f8e4ea5b189078f10dde161746b4520e2f121835abbeb47d5",
    },
    // Blaze v0.20261222.2
    ToolPin {
        tool: "blaze",
        repo: "indexable-inc/blaze",
        os: "macos",
        arch: "aarch64",
        tag: "v0.20261222.2",
        asset: "blaze-v0.20261222.2-aarch64-apple-darwin.tar.gz",
        sha256: "02a3633b38f690a1ccf3d15b8ca09e178ffd8a34b246850846384f657c2a1a7a",
    },
    ToolPin {
        tool: "blaze",
        repo: "indexable-inc/blaze",
        os: "linux",
        arch: "x86_64",
        tag: "v0.20261222.2",
        asset: "blaze-v0.20261222.2-x86_64-unknown-linux-gnu.tar.gz",
        sha256: "b7014a6ecfdf7ab9bfc93412be0e13b27850bb3900fe1dc3818d1cba953f67f4",
    },
    ToolPin {
        tool: "blaze",
        repo: "indexable-inc/blaze",
        os: "linux",
        arch: "aarch64",
        tag: "v0.20261222.2",
        asset: "blaze-v0.20261222.2-aarch64-unknown-linux-gnu.tar.gz",
        sha256: "bcbb24d5f321532d2812377dd41e94626b4f2aaf7d32483c80a4b8fb9c8f61f2",
    },
    // Wild 0.11.0 (Linux)
    ToolPin {
        tool: "wild",
        repo: "wild-linker/wild",
        os: "linux",
        arch: "x86_64",
        tag: "0.11.0",
        asset: "wild-linker-0.11.0-x86_64-unknown-linux-gnu.tar.gz",
        sha256: "25012a78de164686f552b7703b5d0223adab4829c79cd1fb351108221d61c7d8",
    },
    ToolPin {
        tool: "wild",
        repo: "wild-linker/wild",
        os: "linux",
        arch: "aarch64",
        tag: "0.11.0",
        asset: "wild-linker-0.11.0-aarch64-unknown-linux-gnu.tar.gz",
        sha256: "d8c77589f3024230bab58a7792abd4a3871cf097b2342004e1204850f1406071",
    },
    // mold v3.1.0 (Linux)
    ToolPin {
        tool: "mold",
        repo: "rui314/mold",
        os: "linux",
        arch: "x86_64",
        tag: "v3.1.0",
        asset: "mold-3.1.0-x86_64-linux.tar.gz",
        sha256: "9254744b9abdc64614d3a1fdd9b651344f5e41d2519e1a17dc41ff65a37bd76d",
    },
    ToolPin {
        tool: "mold",
        repo: "rui314/mold",
        os: "linux",
        arch: "aarch64",
        tag: "v3.1.0",
        asset: "mold-3.1.0-aarch64-linux.tar.gz",
        sha256: "0d909d590c4e4bdba49722cf7a6c5afabc1475823d27e5af677eb58bb8f4118e",
    },
    // ftl-ts 0.5.10 (experimental)
    ToolPin {
        tool: "ftl-ts",
        repo: "rysana-os/ftlc",
        os: "macos",
        arch: "aarch64",
        tag: "0.5.10",
        asset: "ftl-ts-a64-macos",
        sha256: "0b63f1e4375648bc6dea222eb4bc8d8d0a5f541b02c066241c4e66f659381466",
    },
    ToolPin {
        tool: "ftl-ts",
        repo: "rysana-os/ftlc",
        os: "linux",
        arch: "x86_64",
        tag: "0.5.10",
        asset: "ftl-ts-x64-linux",
        sha256: "e8d9807befb2ed913de38b5ac9141ead14e0855597df1e542d8a4177b916fdec",
    },
    ToolPin {
        tool: "ftl-ts",
        repo: "rysana-os/ftlc",
        os: "linux",
        arch: "aarch64",
        tag: "0.5.10",
        asset: "ftl-ts-a64-linux",
        sha256: "e6666acf69622f452446236039812dccea8f3c8db75987bfea2910d3d2b905fa",
    },
    ToolPin {
        tool: "ftl-ts",
        repo: "rysana-os/ftlc",
        os: "windows",
        arch: "x86_64",
        tag: "0.5.10",
        asset: "ftl-ts-x64-windows",
        sha256: "fc1b0986fd1fb598dba5110317d077c1399b4b91227dc23345c00817d49771e2",
    },
    // ftlc 0.5.10 (experimental)
    ToolPin {
        tool: "ftlc",
        repo: "rysana-os/ftlc",
        os: "macos",
        arch: "aarch64",
        tag: "0.5.10",
        asset: "ftlc-a64-macos",
        sha256: "b66b962851e7daf73c82ddc1793869667c4e09d4eef013b2ba5fe5b07c2dfdf4",
    },
    ToolPin {
        tool: "ftlc",
        repo: "rysana-os/ftlc",
        os: "linux",
        arch: "x86_64",
        tag: "0.5.10",
        asset: "ftlc-x64-linux",
        sha256: "855dd1b0cedc05b9b3780219dd28a95a7ead1ddfec97196647e11a4c7832ebc0",
    },
    ToolPin {
        tool: "ftlc",
        repo: "rysana-os/ftlc",
        os: "linux",
        arch: "aarch64",
        tag: "0.5.10",
        asset: "ftlc-a64-linux",
        sha256: "f977377604264b83574cfd31c743bf8e81283b3dceb4e38df9b5859403158945",
    },
    ToolPin {
        tool: "ftlc",
        repo: "rysana-os/ftlc",
        os: "windows",
        arch: "x86_64",
        tag: "0.5.10",
        asset: "ftlc-x64-windows",
        sha256: "6b450be8d87cf170dc35081f7b5820f1cc814e2d63835669788a701b2efd5603",
    },
];

pub fn lookup_pin(tool: &str, os: &str, arch: &str) -> Option<&'static ToolPin> {
    PINS.iter()
        .find(|p| p.tool == tool && p.os == os && p.arch == arch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sha256::is_valid_sha256_hex;
    use std::collections::HashSet;

    #[test]
    fn all_pins_have_valid_unique_metadata() {
        let mut seen = HashSet::new();
        for pin in PINS {
            assert!(!pin.tool.is_empty());
            assert!(!pin.repo.is_empty());
            assert!(!pin.tag.is_empty());
            assert!(!pin.asset.is_empty());
            assert!(
                is_valid_sha256_hex(pin.sha256),
                "invalid sha256 for {} ({}-{}): {}",
                pin.tool,
                pin.os,
                pin.arch,
                pin.sha256
            );
            assert!(
                seen.insert((pin.tool, pin.os, pin.arch)),
                "duplicate pin for {} ({}-{})",
                pin.tool,
                pin.os,
                pin.arch
            );
        }
    }
}
