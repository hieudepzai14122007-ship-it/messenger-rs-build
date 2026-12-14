//! Fonts.
//!
//! egui's built-in UI font (Ubuntu Light) has no glyphs for most Vietnamese letters
//! (U+1EA0..U+1EF9: "ễ", "ằ", "ộ" ...), and a per-glyph fallback would mix two fonts inside
//! one word. So at startup we load a system sans-serif font that covers Vietnamese and put
//! it first; egui's built-in fonts stay behind it as fallbacks (emoji, symbols).
//! If no system font is found we keep egui's defaults and log a warning.
//!
//! egui's built-in emoji font is a small subset, so the full monochrome Noto Emoji
//! (SIL OFL 1.1, `assets/fonts/NotoEmoji-OFL.txt`) is bundled as the last fallback of
//! every family: without it most emoji in real chats would show as empty boxes.
//!
//! `MESSENGER_FONT=/path/regular.ttf` and `MESSENGER_FONT_BOLD=/path/bold.ttf` override
//! the choice.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::epaint::text::{FontTweak, VariationCoords};
use egui::{FontData, FontDefinitions, FontFamily};

/// Family for bold text (unread chats, names). Falls back to the regular font.
pub fn bold() -> FontFamily {
    FontFamily::Name(BOLD_FAMILY.into())
}

const BOLD_FAMILY: &str = "bold";

/// How to get the bold face of a candidate.
#[derive(Clone, Debug)]
enum Bold {
    File(PathBuf),
    /// Variable font: same file with this `wght` (no variable candidates on Windows).
    #[cfg_attr(windows, allow(dead_code))]
    Weight(f32),
    None,
}

#[derive(Clone, Debug)]
struct Candidate {
    regular: PathBuf,
    /// `wght` for the regular face of a variable font.
    regular_weight: Option<f32>,
    bold: Bold,
}

impl Candidate {
    fn pair(regular: impl Into<PathBuf>, bold: impl Into<PathBuf>) -> Self {
        Self {
            regular: regular.into(),
            regular_weight: None,
            bold: Bold::File(bold.into()),
        }
    }

    #[cfg_attr(windows, allow(dead_code))]
    fn variable(path: impl Into<PathBuf>, regular: f32, bold: f32) -> Self {
        Self {
            regular: path.into(),
            regular_weight: Some(regular),
            bold: Bold::Weight(bold),
        }
    }
}

/// Which font was chosen, for the log.
pub struct Chosen {
    pub regular: PathBuf,
    pub has_bold: bool,
}

/// Install fonts on `ctx`. Returns what was picked (None = egui defaults only).
pub fn install(ctx: &egui::Context) -> Option<Chosen> {
    let mut defs = FontDefinitions::default();
    let chosen = load_system_font(&mut defs);
    add_emoji_fallback(&mut defs);
    match &chosen {
        Some(c) => tracing::info!(font = %c.regular.display(), bold = c.has_bold, "UI font"),
        None => tracing::warn!(
            "no system font with Vietnamese glyphs found; set MESSENGER_FONT=/path/to/font.ttf"
        ),
    }
    ctx.set_fonts(defs);
    chosen
}

fn load_system_font(defs: &mut FontDefinitions) -> Option<Chosen> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("MESSENGER_FONT") {
        candidates.push(Candidate {
            regular: path.into(),
            regular_weight: None,
            bold: std::env::var_os("MESSENGER_FONT_BOLD")
                .map_or(Bold::None, |p| Bold::File(p.into())),
        });
    }
    candidates.extend(platform_candidates());
    #[cfg(all(unix, not(target_os = "macos")))]
    candidates.extend(fontconfig_candidate());

    for c in candidates {
        let Some(regular) = read_font(&c.regular) else {
            continue;
        };
        let regular = Arc::new(regular);
        let mut regular_data = FontData::from_blob(regular.clone(), 0);
        if let Some(w) = c.regular_weight {
            regular_data = regular_data.tweak(weight_tweak(w));
        }
        let bold_data = match &c.bold {
            Bold::File(p) => read_font(p).map(FontData::from_owned),
            Bold::Weight(w) => {
                Some(FontData::from_blob(regular.clone(), 0).tweak(weight_tweak(*w)))
            }
            Bold::None => None,
        };

        defs.font_data
            .insert("system-ui".into(), Arc::new(regular_data));
        let has_bold = bold_data.is_some();
        if let Some(b) = bold_data {
            defs.font_data.insert("system-ui-bold".into(), Arc::new(b));
        }

        let proportional = defs.families.entry(FontFamily::Proportional).or_default();
        proportional.insert(0, "system-ui".into());
        let mut bold_chain = proportional.clone();
        if has_bold {
            bold_chain.insert(0, "system-ui-bold".into());
        }
        defs.families
            .insert(FontFamily::Name(BOLD_FAMILY.into()), bold_chain);
        // Monospace (cookie box): keep Hack, but fall back to the system font for Vietnamese.
        defs.families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("system-ui".into());

        return Some(Chosen {
            regular: c.regular,
            has_bold,
        });
    }

    // Nothing found: make the bold family an alias of the default proportional chain.
    let chain = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    defs.families
        .insert(FontFamily::Name(BOLD_FAMILY.into()), chain);
    None
}

/// Full emoji coverage, behind every other font of every family.
fn add_emoji_fallback(defs: &mut FontDefinitions) {
    const NOTO_EMOJI: &[u8] = include_bytes!("../../assets/fonts/NotoEmoji.ttf");
    defs.font_data.insert(
        "noto-emoji-full".into(),
        Arc::new(FontData::from_static(NOTO_EMOJI)),
    );
    for chain in defs.families.values_mut() {
        chain.push("noto-emoji-full".into());
    }
}

fn weight_tweak(weight: f32) -> FontTweak {
    FontTweak {
        coords: VariationCoords::new([(b"wght", weight)]),
        ..Default::default()
    }
}

/// Read a font file if it looks like TrueType/OpenType (or a collection).
fn read_font(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    let magic = bytes.get(..4)?;
    let ok = matches!(
        magic,
        [0x00, 0x01, 0x00, 0x00] | b"OTTO" | b"true" | b"ttcf"
    );
    if !ok {
        tracing::debug!(path = %path.display(), "not a TrueType/OpenType font, skipped");
        return None;
    }
    Some(bytes)
}

#[cfg(target_os = "windows")]
fn platform_candidates() -> Vec<Candidate> {
    let dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts");
    vec![
        Candidate::pair(dir.join("segoeui.ttf"), dir.join("seguisb.ttf")),
        Candidate::pair(dir.join("segoeui.ttf"), dir.join("segoeuib.ttf")),
        Candidate::pair(dir.join("arial.ttf"), dir.join("arialbd.ttf")),
        Candidate::pair(dir.join("tahoma.ttf"), dir.join("tahomabd.ttf")),
    ]
}

#[cfg(target_os = "macos")]
fn platform_candidates() -> Vec<Candidate> {
    vec![
        // San Francisco (variable): the system UI font, covers Vietnamese.
        Candidate::variable("/System/Library/Fonts/SFNS.ttf", 400.0, 600.0),
        Candidate::pair(
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        ),
        Candidate {
            regular: "/Library/Fonts/Arial Unicode.ttf".into(),
            regular_weight: None,
            bold: Bold::None,
        },
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_candidates() -> Vec<Candidate> {
    let mut v = Vec::new();
    // Noto Sans (Debian/Ubuntu, Arch, Fedora).
    for dir in [
        "/usr/share/fonts/truetype/noto",
        "/usr/share/fonts/noto",
        "/usr/share/fonts/google-noto",
    ] {
        v.push(Candidate::pair(
            format!("{dir}/NotoSans-Regular.ttf"),
            format!("{dir}/NotoSans-SemiBold.ttf"),
        ));
        v.push(Candidate::pair(
            format!("{dir}/NotoSans-Regular.ttf"),
            format!("{dir}/NotoSans-Bold.ttf"),
        ));
    }
    v.push(Candidate::variable(
        "/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf",
        400.0,
        600.0,
    ));
    // Inter.
    v.push(Candidate::pair(
        "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
        "/usr/share/fonts/opentype/inter/Inter-SemiBold.otf",
    ));
    v.push(Candidate::variable(
        "/usr/share/fonts/inter/InterVariable.ttf",
        400.0,
        600.0,
    ));
    // Ubuntu (static, then the variable font of Ubuntu 23.10+).
    v.push(Candidate::pair(
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-M.ttf",
    ));
    v.push(Candidate::variable(
        "/usr/share/fonts/truetype/ubuntu/Ubuntu[wdth,wght].ttf",
        400.0,
        600.0,
    ));
    // DejaVu Sans, Liberation Sans, FreeSans: almost always present.
    for dir in [
        "/usr/share/fonts/truetype/dejavu",
        "/usr/share/fonts/TTF",
        "/usr/share/fonts/dejavu-sans-fonts",
        "/usr/share/fonts/dejavu",
    ] {
        v.push(Candidate::pair(
            format!("{dir}/DejaVuSans.ttf"),
            format!("{dir}/DejaVuSans-Bold.ttf"),
        ));
    }
    for dir in [
        "/usr/share/fonts/truetype/liberation",
        "/usr/share/fonts/truetype/liberation2",
        "/usr/share/fonts/liberation",
        "/usr/share/fonts/liberation-sans-fonts",
    ] {
        v.push(Candidate::pair(
            format!("{dir}/LiberationSans-Regular.ttf"),
            format!("{dir}/LiberationSans-Bold.ttf"),
        ));
    }
    v.push(Candidate::pair(
        "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
        "/usr/share/fonts/truetype/freefont/FreeSansBold.ttf",
    ));
    v
}

#[cfg(not(any(unix, target_os = "windows")))]
fn platform_candidates() -> Vec<Candidate> {
    Vec::new()
}

/// Last resort on Linux/BSD: ask fontconfig for any sans-serif font with Vietnamese.
#[cfg(all(unix, not(target_os = "macos")))]
fn fontconfig_candidate() -> Option<Candidate> {
    let query = |pattern: &str| -> Option<PathBuf> {
        let out = std::process::Command::new("fc-match")
            .args(["--format=%{file}", pattern])
            .output()
            .ok()?;
        let path = String::from_utf8(out.stdout).ok()?;
        let path = PathBuf::from(path.trim());
        path.is_file().then_some(path)
    };
    let regular = query("sans-serif:lang=vi:weight=regular")?;
    let bold = query("sans-serif:lang=vi:weight=bold").filter(|b| *b != regular);
    Some(Candidate {
        regular,
        regular_weight: None,
        bold: bold.map_or(Bold::None, Bold::File),
    })
}
