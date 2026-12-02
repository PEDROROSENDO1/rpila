//! Which GPU renders (`render-gpu`; `docs/MULTI_GPU.md`): the one the config
//! names, else the one the firmware booted with if it can render. A boot
//! display that can't render (simpledrm, the firmware's framebuffer, on the
//! boot GPU's device until a driver takes it over: for good on a virtual
//! machine whose display has no driver) is passed over for the first card
//! that can, and so is one whose device doesn't say it booted (a firmware
//! framebuffer by its driver, `FIRMWARE_DRIVERS`). With no boot GPU at all
//! (a system on a chip), the first other card with screens draws: its GPU,
//! a card of its own with no screens, renders for it through Mesa (kmsro),
//! and outputs on other cards stay off unless `other-gpus` is on.
//!
//! Smithay's `primary_gpu` takes the boot VGA device's card even when it
//! can't render, and Pila would draw on the CPU with the GPU unused.

use std::path::{Path, PathBuf};

use smithay::backend::{
    drm::{DrmNode, NodeType},
    udev::all_gpus,
};
use smithay::reexports::udev;
use tracing::warn;

/// A DRM card of the seat, as `choose` weighs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub path: PathBuf,
    /// Its device number (`DrmNode::dev_id`), which a named node is matched
    /// against: a by-path link or a render node names the same card.
    pub dev: u64,
    /// The firmware booted with it (`boot_vga` on its PCI device).
    pub boot_vga: bool,
    /// It has a render node: a GPU, not a display alone (simpledrm, vkms, a
    /// system on a chip's display controller).
    pub renders: bool,
    /// It has connectors: screens can be plugged into it (a GPU that
    /// renders alone, such as a system on a chip's or a server's, has none).
    pub screens: bool,
    /// The firmware's framebuffer (`FIRMWARE_DRIVERS`: simpledrm and the
    /// like), whether or not its device says it booted (`boot_vga`).
    pub firmware: bool,
}

/// Why a card was chosen, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// `render-gpu` names it.
    Named,
    /// The firmware booted with it.
    Boot,
    /// The first card that can render: the boot one can't, or no card that
    /// can has screens.
    Renders,
    /// No boot GPU (a system on a chip): the first card with screens.
    Screens,
    /// None can render or has screens (llvmpipe draws): the first.
    First,
}

/// The card that renders, of `cards` (in `card_order`), and why: `named`'s
/// (a device number) if it's among them, else as `auto` picks.
pub fn choose(cards: &[Card], named: Option<u64>) -> Option<(&Card, Reason)> {
    let first = |wanted: fn(&Card) -> bool, reason| {
        cards
            .iter()
            .find(|card| wanted(card))
            .map(|card| (card, reason))
    };
    if let Some(card) = named.and_then(|dev| cards.iter().find(|card| card.dev == dev)) {
        return Some((card, Reason::Named));
    }
    if let Some(chosen) = first(|card| card.boot_vga && card.renders, Reason::Boot) {
        return Some(chosen);
    }
    if cards.iter().any(|card| card.boot_vga) {
        // The boot display can't render: a firmware framebuffer, passed over
        // for a GPU that can.
        first(|card| card.renders, Reason::Renders)
            .or_else(|| first(|card| card.boot_vga, Reason::Boot))
    } else {
        // No boot GPU: the screens' card, which its GPU renders for, rather
        // than that GPU, which drives no screen. A firmware framebuffer
        // isn't such a card: a GPU that can render goes first (a virtual
        // machine's display, whose device may not say it booted).
        first(|card| card.screens && card.renders, Reason::Screens)
            .or_else(|| first(|card| card.screens && !card.firmware, Reason::Screens))
            .or_else(|| first(|card| card.renders, Reason::Renders))
            .or_else(|| first(|card| card.screens, Reason::Screens))
            .or_else(|| cards.first().map(|card| (card, Reason::First)))
    }
}

/// The seat's card that renders, as `render-gpu` (`named`: `None` for
/// `auto`) says, and why.
pub fn pick(
    seat: &str,
    named: Option<&Path>,
) -> Result<(PathBuf, Reason), Box<dyn std::error::Error>> {
    let cards = cards(seat)?;
    let wanted = named.and_then(|path| match card_of(path) {
        Some(dev) => Some(dev),
        None => {
            warn!(render_gpu = %path.display(), "render-gpu names no DRM device: picking one");
            None
        }
    });
    let (card, reason) = choose(&cards, wanted).ok_or("no GPU found")?;
    if let Some(path) = named.filter(|_| wanted.is_some() && reason != Reason::Named) {
        warn!(render_gpu = %path.display(), "render-gpu isn't one of the seat's GPUs: picking one");
    }
    Ok((card.path.clone(), reason))
}

/// The seat's cards, in `card_order`.
fn cards(seat: &str) -> std::io::Result<Vec<Card>> {
    let mut cards: Vec<Card> = all_gpus(seat)?
        .into_iter()
        .filter_map(|path| {
            let node = DrmNode::from_path(&path).ok()?;
            Some(Card {
                dev: node.dev_id(),
                boot_vga: boot_vga(&path),
                renders: node.has_render(),
                screens: has_screens(&path),
                firmware: firmware(&path),
                path,
            })
        })
        .collect();
    cards.sort_by_key(|card| card_order(&card.path));
    Ok(cards)
}

/// The order cards are weighed in: by their number (`card2` before
/// `card10`), as udev lists them in no set order.
fn card_order(path: &Path) -> (u32, PathBuf) {
    let number = path
        .file_name()
        .and_then(|name| name.to_str()?.strip_prefix("card")?.parse().ok())
        .unwrap_or(u32::MAX);
    (number, path.to_path_buf())
}

/// Whether the card at `path` has connectors: `/sys/class/drm/<card>-<connector>`.
fn has_screens(path: &Path) -> bool {
    let Some(card) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let prefix = format!("{card}-");
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(&prefix))
    })
}

/// The card a DRM device's path names (a card, its render node, or a link
/// to either), as its device number.
fn card_of(path: &Path) -> Option<u64> {
    let node = DrmNode::from_path(path).ok()?;
    let card = match node.node_with_type(NodeType::Primary) {
        Some(Ok(card)) => card,
        _ => node,
    };
    Some(card.dev_id())
}

/// The drivers of firmware framebuffers, by the name their device's
/// `driver` link has (the kernel's sysfb drivers: their platform driver
/// names, and their DRM names in case one is registered by that).
const FIRMWARE_DRIVERS: &[&str] = &[
    "simple-framebuffer",
    "simpledrm",
    "efi-framebuffer",
    "efidrm",
    "vesa-framebuffer",
    "vesadrm",
    "of-display",
    "ofdrm",
];

/// Whether the card at `path` is a firmware framebuffer: its device's
/// driver is one of `FIRMWARE_DRIVERS`.
fn firmware(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let driver = Path::new("/sys/class/drm").join(name).join("device/driver");
    std::fs::read_link(driver).is_ok_and(|link| {
        link.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| FIRMWARE_DRIVERS.contains(&name))
    })
}

/// Whether the firmware booted with the card at `path`: `boot_vga` on its
/// PCI device, as Smithay reads it.
fn boot_vga(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let Ok(device) = udev::Device::from_syspath(&Path::new("/sys/class/drm").join(name)) else {
        return false;
    };
    matches!(
        device.parent_with_subsystem(Path::new("pci")),
        Ok(Some(pci)) if pci.attribute_value("boot_vga").is_some_and(|value| value == "1")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Card `n`, with connectors.
    fn card(n: u64, boot_vga: bool, renders: bool) -> Card {
        Card {
            path: format!("/dev/dri/card{n}").into(),
            dev: 226 << 8 | n,
            boot_vga,
            renders,
            screens: true,
            firmware: false,
        }
    }

    /// Card `n`, a GPU with no connectors that renders for others.
    fn render_only(n: u64) -> Card {
        Card {
            screens: false,
            ..card(n, false, true)
        }
    }

    fn chosen(cards: &[Card], named: Option<u64>) -> (String, Reason) {
        let (card, reason) = choose(cards, named).unwrap();
        (card.path.display().to_string(), reason)
    }

    #[test]
    fn the_boot_gpu_renders_when_it_can() {
        let cards = [card(0, false, true), card(1, true, true)];
        assert_eq!(
            chosen(&cards, None),
            ("/dev/dri/card1".into(), Reason::Boot)
        );
    }

    #[test]
    fn a_boot_display_that_cant_render_is_passed_over() {
        // simpledrm on the boot VGA device, the GPU's driver elsewhere.
        let cards = [card(0, true, false), card(1, false, true)];
        assert_eq!(
            chosen(&cards, None),
            ("/dev/dri/card1".into(), Reason::Renders)
        );
    }

    #[test]
    fn with_no_gpu_that_renders_the_boot_display_is_drawn_on() {
        let cards = [card(0, false, false), card(1, true, false)];
        assert_eq!(
            chosen(&cards, None),
            ("/dev/dri/card1".into(), Reason::Boot)
        );
        let no_screens = |n| Card {
            screens: false,
            ..card(n, false, false)
        };
        let cards = [no_screens(0), no_screens(1)];
        assert_eq!(
            chosen(&cards, None),
            ("/dev/dri/card0".into(), Reason::First)
        );
        assert!(choose(&[], None).is_none());
    }

    #[test]
    fn a_gpu_with_no_screens_renders_for_the_boot_display_it_replaces() {
        // A cloud GPU: simpledrm on the boot VGA device, a GPU with no
        // connectors, and a virtual display (vkms) for `other-gpus`.
        let cards = [card(0, true, false), render_only(1), card(2, false, false)];
        assert_eq!(
            chosen(&cards, None),
            ("/dev/dri/card1".into(), Reason::Renders)
        );
    }

    #[test]
    fn a_firmware_framebuffer_not_marked_as_booted_is_passed_over_too() {
        // A cloud GPU as found: simpledrm, whose device has no `boot_vga`,
        // and the GPU, with no connectors.
        let simpledrm = Card {
            firmware: true,
            ..card(0, false, false)
        };
        let cards = [simpledrm.clone(), render_only(1)];
        assert_eq!(
            chosen(&cards, None),
            ("/dev/dri/card1".into(), Reason::Renders)
        );
        // With nothing else, it's drawn on.
        assert_eq!(
            chosen(&[simpledrm], None),
            ("/dev/dri/card0".into(), Reason::Screens)
        );
    }

    #[test]
    fn with_no_boot_gpu_the_card_with_screens_draws() {
        // A system on a chip: its display controller (rockchip-drm, no
        // render node) and its GPU (panfrost, no connectors), either way
        // round. The GPU renders for the display through Mesa.
        for cards in [
            [card(0, false, false), render_only(1)],
            [render_only(0), card(1, false, false)],
        ] {
            let display = cards.iter().find(|card| card.screens).unwrap();
            let (chosen, reason) = choose(&cards, None).unwrap();
            assert_eq!((&chosen.path, reason), (&display.path, Reason::Screens));
        }
        // One that renders and has screens is taken over a display alone.
        let cards = [card(0, false, false), card(1, false, true)];
        assert_eq!(
            chosen(&cards, None),
            ("/dev/dri/card1".into(), Reason::Screens)
        );
        // Only GPUs with no screens: the first that renders.
        let cards = [render_only(0), render_only(1)];
        assert_eq!(
            chosen(&cards, None),
            ("/dev/dri/card0".into(), Reason::Renders)
        );
    }

    #[test]
    fn cards_are_weighed_in_the_order_of_their_numbers() {
        let mut paths = ["card10", "card2", "renderD128", "card0"]
            .map(|name| PathBuf::from(format!("/dev/dri/{name}")));
        paths.sort_by_key(|path| card_order(path));
        let names = paths.map(|path| path.file_name().unwrap().to_str().unwrap().to_owned());
        assert_eq!(names, ["card0", "card2", "card10", "renderD128"]);
    }

    #[test]
    fn the_named_gpu_renders_whatever_the_firmware_booted() {
        let cards = [card(0, true, true), card(1, false, true)];
        let named = Some(cards[1].dev);
        assert_eq!(
            chosen(&cards, named),
            ("/dev/dri/card1".into(), Reason::Named)
        );
        // A device not on the seat: picked as with `auto`.
        assert_eq!(
            chosen(&cards, Some(226 << 8 | 7)),
            ("/dev/dri/card0".into(), Reason::Boot)
        );
    }
}
