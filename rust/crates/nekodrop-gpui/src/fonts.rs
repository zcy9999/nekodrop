// SPDX-License-Identifier: GPL-2.0-only
//! Never feed a GDI display name or unchecked settings value to GPUI.
//! Its Windows backend unwraps a failed .SystemUIFont lookup (also when
//! falling back from another missing family).
use std::cell::{Cell, RefCell};

#[derive(Clone)]
pub(super) struct Catalog {
    families: Vec<String>,
    aliases: std::collections::HashMap<String, String>,
    icons: &'static str,
}

fn system_family<'a>(name: &'a str, available: impl Fn(&str) -> bool) -> Option<&'a str> {
    let mut family = name.trim();
    while !family.is_empty() && !family.starts_with(['.', '@']) && !family.contains('\0') {
        // A genuine family ending in "Light" takes priority over its base.
        if available(family) {
            return Some(family);
        }
        let (base, word) = family.rsplit_once(' ')?;
        if !matches!(
            word.to_ascii_lowercase().as_str(),
            "regular"
                | "medium"
                | "thin"
                | "light"
                | "bold"
                | "black"
                | "heavy"
                | "demibold"
                | "semibold"
                | "semilight"
                | "extralight"
                | "extrabold"
                | "ultralight"
                | "ultrabold"
                | "italic"
                | "normal"
                | "semi"
                | "extra"
                | "ultra"
                | "中等"
                | "常规"
                | "粗体"
                | "细体"
        ) {
            return None;
        }
        family = base.trim_end();
    }
    None
}

impl Catalog {
    fn build(system: &str, available: impl Fn(&str) -> bool) -> Self {
        let mut families = Vec::new();
        if let Some(family) = system_family(system, &available) {
            families.push(family.to_owned());
        }
        for family in [
            "Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", "Tahoma",
        ] {
            if !families.iter().any(|v| v.eq_ignore_ascii_case(family)) && available(family) {
                families.push(family.to_owned());
            }
        }
        if families.is_empty() {
            // DirectWrite enumeration itself failed: use the Windows baseline,
            // not the unverified system alias or a stale saved override.
            families.push("Segoe UI".into());
        }
        let icons = if available("Segoe Fluent Icons") {
            "Segoe Fluent Icons"
        } else if available("Segoe MDL2 Assets") {
            "Segoe MDL2 Assets"
        } else {
            ""
        };
        let aliases = families.iter().map(|n| (n.to_lowercase(), n.clone())).collect();
        Self { families, icons, aliases }
    }

    fn index(&self, saved: &str) -> Option<usize> {
        self.families.iter().position(|name| name.eq_ignore_ascii_case(saved))
            .or_else(|| self.aliases.get(&saved.to_lowercase())
                .and_then(|canonical| self.families.iter().position(|n| n == canonical)))
    }

    fn add(&mut self, names: Vec<String>, available: impl Fn(&str) -> bool) {
        let mut names: Vec<_> = names.into_iter().filter(|n| {
            !n.trim().is_empty() && !n.starts_with(['.', '@']) && !n.chars().any(char::is_control)
        }).collect();
        if names.is_empty() { return; }
        let existing = names.iter().find_map(|n| self.aliases.get(&n.to_lowercase()));
        let family = if let Some(known) = existing {
            known.clone()
        } else {
            let Some(name) = names.iter().find(|n| available(n)) else { return };
            self.families.push(name.clone());
            name.clone()
        };
        if names.iter().any(|n| n.starts_with("Ark Pixel ")) {
            names.push("方舟像素".to_owned() + &family);
        }
        for name in names {
            self.aliases.insert(name.to_lowercase(), family.clone());
        }
    }

    fn filtered(&self, query: &str) -> Vec<(String,String)> {
        let query = query.trim().to_lowercase();
        let matches: std::collections::HashSet<&str> = self.aliases.iter()
            .filter(|(key,_)| !query.is_empty() && key.contains(&query))
            .map(|(_,v)| v.as_str()).collect();
        self.families.iter().filter(|n| query.is_empty() || matches.contains(n.as_str())
            || n.to_lowercase().contains(&query)).map(|n| (n.clone(),n.clone())).collect()
    }
}

#[cfg(windows)]
fn load(full: bool, saved: &str) -> Catalog {
    use windows::{
        Win32::{
            Graphics::{DirectWrite::*, Gdi::LOGFONTW},
            UI::WindowsAndMessaging::*,
        },
        core::HSTRING,
    };
    // Match the same local-only DirectWrite font set and query as GPUI.
    // No fonts are installed and no Windows preferences are changed.
    unsafe {
        let mut info = LOGFONTW::default();
        let _ = SystemParametersInfoW(
            SPI_GETICONTITLELOGFONT,
            std::mem::size_of::<LOGFONTW>() as u32,
            Some(std::ptr::addr_of_mut!(info).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let len = info
            .lfFaceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.lfFaceName.len());
        let system = String::from_utf16_lossy(&info.lfFaceName[..len]);
        let collection = (|| {
            let factory: IDWriteFactory3 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let mut collection = None;
            factory
                .GetSystemFontCollection(false, &mut collection, full)
                .ok()?;
            collection
        })();
        let fonts = collection.as_ref().and_then(|c| c.GetFontSet().ok());
        let available = |name: &str| {
            let Some(fonts) = &fonts else { return false };
            let Ok(faces) = fonts.GetMatchingFonts(
                &HSTRING::from(name),
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            ) else {
                return false;
            };
            (0..faces.GetFontCount()).any(|i| {
                faces
                    .GetFontFaceReference(i)
                    .and_then(|f| f.CreateFontFace())
                    .is_ok()
            })
        };
        let mut c = Catalog::build(&system, available);
        if !saved.is_empty() {
            c.add(vec![saved.to_owned()], available);
        }
        if full && let Some(collection) = collection {
            let pinned = c.families.len();
            for i in 0..collection.GetFontFamilyCount() {
                let Ok(names) = collection.GetFontFamily(i).and_then(|f| f.GetFamilyNames()) else { continue };
                let aliases = (0..names.GetCount()).filter_map(|j| {
                    let len = names.GetStringLength(j).ok()? as usize;
                    if len > 1024 { return None; }
                    let mut buf = vec![0; len + 1];
                    names.GetString(j, &mut buf).ok()?;
                    String::from_utf16(&buf[..len]).ok()
                }).collect();
                c.add(aliases, available);
            }
            c.families[pinned..].sort_by_cached_key(|s| s.to_lowercase());
        }
        c
    }
}

#[cfg(not(windows))]
fn load(_: bool, _: &str) -> Catalog {
    Catalog::build("", |_| false)
}

// Keep the fast startup path for automatic mode. Only the menu and a
// non-default saved choice need the complete local DirectWrite collection.
thread_local! {
    static FULL: RefCell<Option<Catalog>> = const { RefCell::new(None) };
    static SELECTED: Cell<Option<&'static str>> = const { Cell::new(None) };
    static EXTERNAL: RefCell<Option<(String, Catalog)>> = const { RefCell::new(None) };
    static USED: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

pub fn scan() -> Catalog {
    load(true, "")
}
pub fn refresh(catalog: Catalog) {
    EXTERNAL.with_borrow_mut(|slot| *slot = None);
    FULL.with_borrow_mut(|slot| *slot = Some(catalog));
}

fn resolve(saved: &str) -> Option<&'static str> {
    if saved.is_empty() { return None; }
    // A saved selection may change outside the picker. Validate just that
    // family at startup and cache misses too, until the next explicit refresh.
    let lookup = |c: &Catalog| {
        let name = &c.families[c.index(saved)?];
        // GPUI uses static family references. Intern only actual selections.
        Some(USED.with_borrow_mut(|used| {
            if let Some(&known) = used.iter().find(|&&n| n == name.as_str()) { return known; }
            let face: &'static str = Box::leak(name.clone().into_boxed_str());
            used.push(face);
            face
        }))
    };
    FULL.with_borrow(|slot| {
        if let Some(c) = slot {
            if let Some(name) = lookup(c) { return Some(name); }
        }
        EXTERNAL.with_borrow_mut(|last| {
            if last.as_ref().is_none_or(|(key, _)| key != saved) {
                *last = Some((saved.to_owned(), load(false, saved)));
            }
            lookup(&last.as_ref()?.1)
        })
    })
}

// GPUI 0.2.2 drops DirectWrite's vertical glyph offsets. The fallback for
// Thai, Leelawadee UI, needs them to lift a tone mark above a vowel; Tahoma's
// marks sit within a pixel of their place without.
fn auto_face(c: &Catalog) -> &str {
    let thai = super::L::code() == "th";
    &c.families[c.index("Tahoma").filter(|_| thai).unwrap_or(0)]
}

pub fn activate(saved: &str) -> bool {
    let index = resolve(saved);
    SELECTED.replace(index) != index
}
// A theme's font replaces only the automatic choice, never the user's own.
thread_local! {
    static THEME: Cell<Option<&'static str>> = const { Cell::new(None) };
    static WANTED: std::cell::RefCell<Option<(String, Option<Vec<u8>>)>> = const { std::cell::RefCell::new(None) };
    static LOADED: std::cell::RefCell<Vec<(String, &'static str)>> = const { std::cell::RefCell::new(Vec::new()) };
}
pub fn request(font: Option<(String, Option<Vec<u8>>)>) {
    if font.is_none() {
        THEME.set(None);
    }
    WANTED.set(font);
}
/// GPUI can only add fonts, so each bundled file is registered once per run.
pub fn load_theme(cx: &gpui::App) {
    let Some((name, bytes)) = WANTED.take() else { return };
    let key = match &bytes {
        Some(b) => {
            use sha2::Digest;
            format!("{:x}", sha2::Sha256::digest(b))
        }
        None => name.clone(),
    };
    let known = LOADED.with_borrow(|l| l.iter().find(|(k, _)| *k == key).map(|(_, f)| *f));
    if let Some(family) = known {
        THEME.set(Some(family));
        return;
    }
    let text = cx.text_system();
    let asked = name.split_once('#').map_or(name.as_str(), |(_, family)| family).to_owned();
    let before = text.all_font_names();
    let family = match bytes {
        Some(b) => {
            if text.add_fonts(vec![b.into()]).is_err() {
                None
            } else {
                let after = text.all_font_names();
                after.iter().find(|n| n.eq_ignore_ascii_case(&asked))
                    .or_else(|| after.iter().find(|n| !before.contains(n)))
                    .cloned()
            }
        }
        None => before.iter().find(|n| n.eq_ignore_ascii_case(&asked)).cloned(),
    }
    // GPUI stops on a family it cannot find, so only confirmed names pass.
    .filter(|n| !n.starts_with('.'));
    let family = family.map(|f| &*Box::leak(f.into_boxed_str()));
    if let Some(f) = family {
        LOADED.with_borrow_mut(|l| l.push((key, f)));
    }
    THEME.set(family);
}
pub fn ui_face() -> &'static str {
    SELECTED.get().or_else(|| THEME.get()).unwrap_or_else(|| auto_face(catalog()))
}
fn catalog() -> &'static Catalog {
    static BASE: std::sync::OnceLock<Catalog> = std::sync::OnceLock::new();
    BASE.get_or_init(|| load(false, ""))
}
pub fn icon_face() -> &'static str {
    let icons = catalog().icons;
    if icons.is_empty() { ui_face() } else { icons }
}
pub fn label(saved: &str) -> String {
    resolve(saved).map(str::to_owned).unwrap_or_else(|| format!("{} · {}", super::L::t("lang.auto"), auto_face(catalog())))
}
pub fn choices(query: &str) -> Vec<(String, String)> {
    let mut out = FULL.with_borrow(|slot| slot.as_ref().map(|c| c.filtered(query)).unwrap_or_default());
    if query.trim().is_empty() { out.insert(0, (String::new(), label(""))); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gdi_weight_aliases_do_not_reach_gpui() {
        for family in ["HarmonyOS Sans", "MiSans", "PingFang SC"] {
            let name = format!("{family} Medium");
            let c = Catalog::build(&name, |n| n == family || n == "Segoe UI");
            assert_eq!(c.families[0], family);
            assert_eq!(c.index(&name), None);
            assert_eq!(c.index("segoe ui"), Some(1));
        }
        assert_eq!(
            system_family("Example Semi Bold", |n| n == "Example"),
            Some("Example")
        );
        assert_eq!(
            system_family("Example Light", |_| true),
            Some("Example Light")
        );
        assert_eq!(system_family(".SystemUIFont", |_| true), None);
        assert_eq!(system_family("Example Unknown", |n| n == "Example"), None);
    }
    #[test]
    fn local_aliases_and_unavailable_faces() {
        let mut c = Catalog::build("", |_| false);
        c.add(vec!["Ark Pixel 12px Prop zh-Hans".into()], |_| true);
        c.add(vec!["Example".into(), "示例字体".into()], |_| true);
        c.add(vec!["示例字体".into()], |_| true);
        c.add(vec!["@vertical".into(), ".hidden".into()], |_| true);
        c.add(vec!["Missing".into()], |_| false);
        assert_eq!(c.filtered("方舟像素"), c.filtered("ARK PIXEL"));
        assert_eq!(c.filtered("pixel").len(), 1);
        assert_eq!(c.filtered("示例")[0].0, "Example");
        assert_eq!(c.families.len(), 3);
    }
    #[test]
    fn missing_override_and_failed_enumeration_are_safe() {
        let c = Catalog::build("Missing Medium", |n| n == "Segoe UI");
        assert_eq!(c.families, ["Segoe UI"]);
        assert_eq!(c.index("Gone"), None);
        assert_eq!(Catalog::build("bogus", |_| false).families, ["Segoe UI"]);
    }
    #[cfg(windows)]
    #[test]
    fn installed_faces_are_explicit() {
        let c = load(true, "");
        assert!(c.families.len() > 4);
        let last = c.families.last().unwrap().clone();
        assert_eq!(resolve(&last), Some(last.as_str()));
        refresh(c.clone());
        assert!(choices(&last).iter().any(|(name, _)| name == &last));
        println!("Windows resolved: {:?}; icons: {}", c.families, icon_face());
        assert!(!ui_face().starts_with('.'));
        assert!(!icon_face().starts_with('.'));
    }
}
