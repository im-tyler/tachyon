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
    // mr-boxington (mbx) v2.7.2
    ToolPin {
        tool: "mbx",
        repo: "jdx/mr-boxington",
        os: "macos",
        arch: "aarch64",
        tag: "v2.7.2",
        asset: "mbx-aarch64-apple-darwin.tar.gz",
        sha256: "607b4d1d40c8c1dcbe4f08e53d6ffd817fd193b657d91fe501662a76909785a8",
    },
    ToolPin {
        tool: "mbx",
        repo: "jdx/mr-boxington",
        os: "linux",
        arch: "x86_64",
        tag: "v2.7.2",
        asset: "mbx-x86_64-unknown-linux-gnu.tar.gz",
        sha256: "a7b32be3104d313dfac5da1b01edeafaf3255b9a3549b46560d47be9720e2630",
    },
    ToolPin {
        tool: "mbx",
        repo: "jdx/mr-boxington",
        os: "linux",
        arch: "aarch64",
        tag: "v2.7.2",
        asset: "mbx-aarch64-unknown-linux-gnu.tar.gz",
        sha256: "f9f99354e0d92a52b995e042f72eb87b0221c60f6ecdcec3c0681936e32b8db1",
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
    // ftl-ts 0.6.2 (experimental)
    ToolPin {
        tool: "ftl-ts",
        repo: "rysana-os/ftlc",
        os: "macos",
        arch: "aarch64",
        tag: "0.6.2",
        asset: "ftl-ts-a64-macos",
        sha256: "831dd74d2af5606d71a4fe5d7fd7b20f782432c1775f04239214ce22b1a7cd17",
    },
    ToolPin {
        tool: "ftl-ts",
        repo: "rysana-os/ftlc",
        os: "linux",
        arch: "x86_64",
        tag: "0.6.2",
        asset: "ftl-ts-x64-linux",
        sha256: "d073b3f7d6947e0a0df33fe85ee5a1bfbe3facd328ebe1dd85812bc8dbf03841",
    },
    ToolPin {
        tool: "ftl-ts",
        repo: "rysana-os/ftlc",
        os: "linux",
        arch: "aarch64",
        tag: "0.6.2",
        asset: "ftl-ts-a64-linux",
        sha256: "9d38355b854ae37d841ffd10359a2b72dbbc9d811d1bc17e121c00f564134c21",
    },
    ToolPin {
        tool: "ftl-ts",
        repo: "rysana-os/ftlc",
        os: "windows",
        arch: "x86_64",
        tag: "0.6.2",
        asset: "ftl-ts-x64-windows",
        sha256: "edde9f74aa48709466790a62e0b452a0f304dc08d6f91c4c8142628cac4d7bc7",
    },
    // ftlc 0.6.2 (experimental)
    ToolPin {
        tool: "ftlc",
        repo: "rysana-os/ftlc",
        os: "macos",
        arch: "aarch64",
        tag: "0.6.2",
        asset: "ftlc-a64-macos",
        sha256: "3f081ea65947327bc62a0c39e0326e93cad166b48c94a3a820c9c88a1a7d5bd2",
    },
    ToolPin {
        tool: "ftlc",
        repo: "rysana-os/ftlc",
        os: "linux",
        arch: "x86_64",
        tag: "0.6.2",
        asset: "ftlc-x64-linux",
        sha256: "67616cd9ab90d3e6ac9d6ac946d29fc38cf2ae6886465ee05f58a2b10b506d68",
    },
    ToolPin {
        tool: "ftlc",
        repo: "rysana-os/ftlc",
        os: "linux",
        arch: "aarch64",
        tag: "0.6.2",
        asset: "ftlc-a64-linux",
        sha256: "6d856ee44332223061b4c559b2f54d5510e0407d660e20d5649019a7e4adeed6",
    },
    ToolPin {
        tool: "ftlc",
        repo: "rysana-os/ftlc",
        os: "windows",
        arch: "x86_64",
        tag: "0.6.2",
        asset: "ftlc-x64-windows",
        sha256: "95d8915ef428deccd4f99a93add452f0519f0e970459fab77f4328aca242aaf8",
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
