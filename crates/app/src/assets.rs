use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::{AssetSource, Result, SharedString};

macro_rules! embedded {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/", $path)) as &[u8])),*]
    };
}

const EMBEDDED: &[(&str, &[u8])] = embedded![
    "icons/audio-lines-filled.svg",
    "icons/captions-filled.svg",
    "icons/pin-filled.svg",
    "icons/rectangle-horizontal-filled.svg",
    "brand/7tv.svg",
    "brand/bttv.svg",
    "brand/ffz.svg",
    "brand/twitch.svg",
    "brand/icon.svg",
    "brand/icon-ping.svg",
    "brand/appicon.png",
    "brand/owo-logo.png",
    "brand/owo-supporter.png",
    "fonts/Outfit-Regular.ttf",
    "fonts/Outfit-Medium.ttf",
    "fonts/Outfit-SemiBold.ttf",
    "fonts/Outfit-Bold.ttf",
];

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        Activity,
        Archive,
        AppWindow,
        ArrowDownAZ,
        ArrowRightLeft,
        AtSign,
        AudioLines,
        BellOff,
        BellRing,
        Music2,
        CalendarDays,
        Captions,
        CheckCheck,
        CircleDot,
        CirclePlus,
        Clock,
        Columns2,
        Copy,
        CornerDownLeft,
        CornerUpLeft,
        Database,
        Download,
        Eraser,
        Eye,
        EyeOff,
        FaceSlightlySmiling,
        File,
        FileBraces,
        Flag,
        Gamepad2,
        Gift,
        Globe,
        GripVertical,
        Hash,
        Highlighter,
        IdCard,
        Image,
        Images,
        KeyRound,
        Keyboard,
        Layers,
        Layers2,
        Link2,
        LogOut,
        Maximize,
        Megaphone,
        MessageCirclePlus,
        MessageSquare,
        MessagesSquare,
        Minimize,
        Monitor,
        Paintbrush,
        PanelRightClose,
        PanelRightOpen,
        Paperclip,
        Pause,
        Pencil,
        PictureInPicture2,
        PinOff,
        Play,
        Power,
        Radio,
        RectangleHorizontal,
        RefreshCcw,
        Reply,
        RotateCcw,
        RotateCcwClock,
        Save,
        ScrollText,
        SendHorizontal,
        Shield,
        ShieldAlert,
        ShieldCheck,
        SlidersHorizontal,
        SpellCheck,
        Sword,
        Trash,
        Tv,
        Type,
        Undo2,
        Ungroup,
        Unlink2,
        Upload,
        UserCog,
        UserPlus,
        UserX,
        Users,
        Volume1,
        Volume2,
        VolumeX,
        X,
        Zap,
    ]
);

pub struct AppAssets;

impl AppAssets {
    pub fn get(path: &str) -> Option<&'static [u8]> {
        #[cfg(nightly_build)]
        if path == "brand/appicon.png" {
            return Some(include_bytes!("../packaging/icons/nightly/256x256.png"));
        }
        EMBEDDED
            .iter()
            .find(|(candidate, _)| *candidate == path)
            .map(|(_, bytes)| *bytes)
    }

    pub fn fonts() -> Vec<Cow<'static, [u8]>> {
        EMBEDDED
            .iter()
            .filter(|(path, _)| path.starts_with("fonts/") && path.ends_with(".ttf"))
            .map(|(_, bytes)| Cow::Borrowed(*bytes))
            .collect()
    }
}

pub fn window_icon() -> Option<Arc<image::RgbaImage>> {
    static ICON: std::sync::OnceLock<Option<Arc<image::RgbaImage>>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let bytes = AppAssets::get("brand/appicon.png")?;
        match image::load_from_memory_with_format(bytes, image::ImageFormat::Png) {
            Ok(icon) => Some(Arc::new(icon.into_rgba8())),
            Err(error) => {
                tracing::warn!(%error, "failed to decode window icon");
                None
            }
        }
    })
    .clone()
}

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = Self::get(path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut entries: Vec<SharedString> = EMBEDDED
            .iter()
            .filter(|(candidate, _)| candidate.starts_with(path))
            .map(|(candidate, _)| SharedString::from(*candidate))
            .collect();
        entries.extend(ExtraIcons.list(path)?);
        entries.extend(gpui_kit::assets::Assets.list(path)?);
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_icon_decodes_bundled_app_icon() {
        let icon = window_icon().expect("bundled app icon should decode");
        assert_eq!(icon.dimensions(), (256, 256));
    }
}
