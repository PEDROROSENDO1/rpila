//! Which GPU renders (`render-gpu`; `docs/MULTI_GPU.md`): the one the config
//! names, else the one the firmware booted with if it can render, else the
//! first that can.
//!
//! Smithay's `primary_gpu` takes the boot VGA device's card even when it
//! can't render: simpledrm, the firmware's framebuffer, sits there until a
//! GPU's driver takes it over (for good on a virtual machine whose display
//! has no driver), and Pila would draw on the CPU with the GPU unused.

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
    /// It has a render node: a GPU, not a display alone (simpledrm, vkms).
    pub renders: bool,
}

/// Why a card was chosen, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// `render-gpu` names it.
    Named,
    /// The firmware booted with it.
    Boot,
    /// The first card that can render, the boot one being unable to.
    Renders,
    /// None can render (llvmpipe draws): the first.
    First,
}

/// The card that renders, of `cards` (sorted by path), and why: `named`'s
/// (a device number) if it's among them, else as `auto` picks.
pub fn choose(cards: &[Card], named: Option<u64>) -> Option<(&Card, Reason)> {
    let named = named.and_then(|dev| cards.iter().find(|card| card.dev == dev));
    named
        .map(|card| (card, Reason::Named))
        .or_else(|| {
            cards
                .iter()
                .find(|card| card.boot_vga && card.renders)
                .map(|card| (card, Reason::Boot))
        })
        .or_else(|| {
            cards
                .iter()
                .find(|card| card.renders)
                .map(|card| (card, Reason::Renders))
        })
        .or_else(|| {
            cards
                .iter()
                .find(|card| card.boot_vga)
                .map(|card| (card, Reason::Boot))
        })
        .or_else(|| cards.first().map(|card| (card, Reason::First)))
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

/// The seat's cards, sorted by path.
fn cards(seat: &str) -> std::io::Result<Vec<Card>> {
    Ok(all_gpus(seat)?
        .into_iter()
        .filter_map(|path| {
            let node = DrmNode::from_path(&path).ok()?;
            Some(Card {
                dev: node.dev_id(),
                boot_vga: boot_vga(&path),
                renders: node.has_render(),
                path,
            })
        })
        .collect())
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

    fn card(n: u64, boot_vga: bool, renders: bool) -> Card {
        Card {
            path: format!("/dev/dri/card{n}").into(),
            dev: 226 << 8 | n,
            boot_vga,
            renders,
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
        let cards = [card(0, false, false), card(1, false, false)];
        assert_eq!(
            chosen(&cards, None),
            ("/dev/dri/card0".into(), Reason::First)
        );
        assert!(choose(&[], None).is_none());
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
