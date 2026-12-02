//! The apps this shell runs: the system apps, compiled in and dispatched
//! statically (decision 0018). Home and All apps show them in this order.

use tvos_app::Manifest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemApp {
    Files,
    Jellyfin,
    Settings,
}

/// Every app, in the order Home, All apps and Settings > Apps show them.
pub const ALL: [SystemApp; 3] = [SystemApp::Files, SystemApp::Settings, SystemApp::Jellyfin];

impl SystemApp {
    pub fn manifest(self) -> &'static Manifest {
        match self {
            SystemApp::Files => &tvos_app_files::MANIFEST,
            SystemApp::Jellyfin => &tvos_app_jellyfin::MANIFEST,
            SystemApp::Settings => &tvos_app_settings::MANIFEST,
        }
    }

    pub fn by_id(id: &str) -> Option<SystemApp> {
        ALL.into_iter().find(|a| a.manifest().id == id)
    }
}

/// The design system's name for an app icon (see `app::icon`).
pub fn icon_name(i: tvos_app::Icon) -> &'static str {
    match i {
        tvos_app::Icon::Folder => "folder",
        tvos_app::Icon::Gear => "gear",
        tvos_app::Icon::Jellyfin => "jellyfin",
    }
}

/// Two letters for a tile without an icon.
pub fn mono(m: &Manifest) -> String {
    m.name.chars().take(2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG relative luminance of 0xRRGGBB.
    fn luminance(c: u32) -> f64 {
        let ch = |v: u32| {
            let s = (v & 0xFF) as f64 / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c >> 16) + 0.7152 * ch(c >> 8) + 0.0722 * ch(c)
    }

    #[test]
    fn ids_are_unique_and_found() {
        for a in ALL {
            assert_eq!(SystemApp::by_id(a.manifest().id), Some(a));
            assert_eq!(ALL.iter().filter(|b| b.manifest().id == a.manifest().id).count(), 1);
        }
        assert_eq!(SystemApp::by_id("tvos.nothing"), None);
    }

    #[test]
    fn tiles_differ_and_keep_their_white_icon_readable() {
        for a in ALL {
            let m = a.manifest();
            assert_eq!(ALL.iter().filter(|b| b.manifest().color == m.color).count(), 1, "{} shares its colour", m.name);
            let contrast = 1.05 / (luminance(m.color) + 0.05);
            assert!(contrast >= 3.0, "white on {}'s tile: {contrast:.2}:1", m.name);
        }
    }
}
