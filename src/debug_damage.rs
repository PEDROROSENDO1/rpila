//! `PILA_DEBUG_DAMAGE=1`: each frame tints red what it redraws, the damage
//! its elements bring, for finding what redraws more than it should.
//!
//! Every backend's frame adds the tint in front (`add`) after building its
//! elements (`render::frame_elements`); captures don't, and on bare metal
//! they aren't filled from the tinted frame (`udev/draw.rs`). The damage is
//! measured by a tracker of the overlay's own per output, in its user data,
//! on the elements without the tint, so the tint doesn't feed itself. It
//! asks for no redraw: a tint stays until the output's next frame, which
//! redraws where it was. Off, it costs one check of a value read once.

use std::{cell::RefCell, sync::OnceLock};

use smithay::{
    backend::renderer::{
        damage::OutputDamageTracker,
        element::{
            solid::{SolidColorBuffer, SolidColorRenderElement},
            Kind,
        },
    },
    output::Output,
    utils::{Logical, Physical, Rectangle, Scale, Size, Transform},
};

use crate::render::PilaRenderElement;

/// Red at a quarter, premultiplied.
const TINT: [f32; 4] = [0.25, 0.0, 0.0, 0.25];

/// Whether `PILA_DEBUG_DAMAGE=1` (read once).
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("PILA_DEBUG_DAMAGE").is_ok_and(|value| value == "1"))
}

/// An output's overlay, in its user data.
#[derive(Default)]
struct Overlay(RefCell<Option<Tracked>>);

struct Tracked {
    tracker: OutputDamageTracker,
    size: Size<i32, Physical>,
    scale: Scale<f64>,
    tints: Vec<SolidColorBuffer>,
}

/// With `PILA_DEBUG_DAMAGE=1`, put in front of `elements` (a frame of
/// `output`, `size` in logical pixels) a tint over what changed in them
/// since its last frame.
pub fn add(
    output: &Output,
    size: Size<i32, Logical>,
    scale: Scale<f64>,
    elements: &mut Vec<PilaRenderElement>,
) {
    if !enabled() {
        return;
    }
    let size = size.to_physical_precise_round(scale);
    let overlay = output.user_data().get_or_insert(Overlay::default);
    let mut slot = overlay.0.borrow_mut();
    let tracked = match &mut *slot {
        Some(tracked) if tracked.size == size && tracked.scale == scale => tracked,
        slot => slot.insert(Tracked {
            tracker: OutputDamageTracker::new(size, scale, Transform::Normal),
            size,
            scale,
            tints: Vec::new(),
        }),
    };
    let damage: Vec<Rectangle<i32, Physical>> = match tracked.tracker.damage_output(1, elements) {
        Ok((Some(rects), _)) => rects.clone(),
        _ => return,
    };
    tracked.tints.resize_with(damage.len(), Default::default);
    let tints = damage
        .iter()
        .zip(&mut tracked.tints)
        .map(|(rect, buffer)| {
            let logical = rect.to_f64().to_logical(scale).to_i32_round::<i32>();
            buffer.update(logical.size, TINT);
            PilaRenderElement::Solid(SolidColorRenderElement::from_buffer(
                buffer,
                rect.loc,
                scale,
                1.0,
                Kind::Unspecified,
            ))
        })
        .collect::<Vec<_>>();
    elements.splice(0..0, tints);
}
