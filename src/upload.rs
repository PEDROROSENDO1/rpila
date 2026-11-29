//! Clients' shm buffers uploaded when they're committed, not in the frame that
//! shows them (see "Uploads" in docs/ARCHITECTURE.md).
//!
//! A buffer in shared memory reaches the GPU as a copy the CPU makes
//! (`GlesRenderer::import_shm_buffer`: `glTexImage2D`, `glTexSubImage2D` of its
//! damage). Smithay makes it when the frame's elements are built, so a frame
//! showing a whole-screen picture (swaybg's, a fullscreen foot scrolling) pays
//! milliseconds for it on top of its own work, and on bare metal a frame held to
//! be drawn close to its vblank (`udev/render_late.rs`) may miss it. Made at the
//! commit instead, which comes early in the period, the copy is done when the
//! frame is built and finds the texture there (Smithay keeps it per renderer:
//! the one `Backend::renderer` lends is the one frames build their elements
//! with). Its time is counted apart, `uploads` on `pila::frames`.
//!
//! Only for what a frame would upload anyway: a surface shown on an output
//! (not a minimized window, nor one on another workspace; while locked, only
//! a lock surface), once between frames (a client committing faster than the
//! outputs refresh leaves the rest to the frame, as before: Smithay gives the
//! frame the damage since the last commit uploaded).

use std::cell::Cell;
use std::time::Instant;

use smithay::backend::renderer::{
    buffer_type,
    gles::GlesTexture,
    utils::{import_surface_tree, RendererSurfaceStateUserData},
    BufferType, ContextId, Renderer,
};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::compositor::{
    is_sync_subsurface, with_states, with_surface_tree_downward, TraversalAction,
};

use crate::{sync::Locked, Pila};

/// The frame (`Pila::frames_drawn`) after which a surface's buffer was last
/// uploaded at its commit: one upload per surface between frames.
#[derive(Default)]
struct UploadedAfter(Cell<Option<u64>>);

impl Pila {
    /// Upload the shm buffers `surface`'s commit brought, if a frame will
    /// show them (see the module docs). Called from the commit handler.
    pub fn upload_committed(&mut self, surface: &WlSurface) {
        // A sync subsurface's state applies with its parent's commit.
        if is_sync_subsurface(surface) {
            return;
        }
        if self.is_locked() && !self.is_lock_surface(surface) {
            return;
        }
        if self
            .surface_outputs(surface)
            .is_none_or(|outputs| outputs.is_empty())
        {
            return;
        }
        let frame = self.frames_drawn;
        let uploaded = with_states(surface, |states| {
            states
                .data_map
                .get::<UploadedAfter>()
                .is_some_and(|after| after.0.get() == Some(frame))
        });
        if uploaded {
            return;
        }
        // Most clients' buffers are dmabufs: no renderer asked for them.
        if !needs_upload(surface, None) {
            return;
        }
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        let Some(mut renderer) = backend.renderer() else {
            return;
        };
        if !needs_upload(surface, Some(&renderer.context_id())) {
            return;
        }
        let size = with_states(surface, |states| {
            states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|s| s.locked().buffer_size())
                .map(|sz| (sz.w, sz.h))
        });
        let started = Instant::now();
        if let Err(err) = import_surface_tree(&mut *renderer, surface) {
            // The frame tries again.
            tracing::debug!(%err, "a committed buffer couldn't be uploaded");
        }
        let cpu = started.elapsed();
        drop(renderer);
        with_states(surface, |states| {
            states
                .data_map
                .get_or_insert(UploadedAfter::default)
                .0
                .set(Some(frame));
        });
        self.early_uploads += 1;
        self.record_upload(cpu, size);
    }

    /// Make room in the renderer for uploads of a buffer the size of the
    /// largest output (Smithay's `GlesRenderer::reserve_shm_uploads`), so
    /// the first whole-screen picture's commit (swaybg's) finds it ready
    /// instead of paying for it on the event loop. Called as outputs are
    /// set up or gone, as their modes, scales and places change
    /// (`Pila::fit_to_outputs`) and, nested, once a resize has settled.
    /// Making room waits for the GPU to be done with both buffers, so it's
    /// asked only when the room or limit it would make is new, the
    /// renderer is, or a buffer holds less than it (`Reserved`). Uploads of
    /// up to every output's pixels together, at 8 bytes a pixel (a window
    /// across all of them, in the widest format), grow it; larger ones,
    /// which no window on screen needs, are copied without it rather than
    /// leave it that large for good. On a fractional scale the limit counts
    /// an output's pixels at the integer scale above it, which clients
    /// without fractional-scale-v1 draw at (`scale::buffer_scale`): 2.56
    /// times as many at 1.25. The room made ahead doesn't: most clients
    /// draw at the output's own pixels, and room for the others would be
    /// kept for good (two buffers of 85 MB for a 3840x2160 panel at 1.25)
    /// and filled on the event loop at each scale change. The cost falls
    /// on those others instead: the two buffers take turns, so their first
    /// two whole-screen commits each grow one, on the event loop
    /// (allocated, mapped and filled: tens of milliseconds at that size),
    /// and those frames may miss a refresh; again after the limit drops
    /// under what they grew to (`reserve_shm_uploads` makes them `bytes`
    /// again). Growing them off the event loop would take a change to
    /// Smithay. A window across outputs, or a format of 8 bytes a pixel,
    /// grows them the same way.
    pub fn reserve_uploads(&mut self) {
        let outputs: Vec<(usize, usize)> = self
            .space
            .outputs()
            .filter_map(|output| {
                let mode = output.current_mode()?;
                let pixels = mode.size.w.max(0) as usize * mode.size.h.max(0) as usize;
                let scale = crate::scale::output_scale(output);
                let ratio = crate::scale::buffer_scale(scale) as f64 / scale.x;
                Some((pixels, (pixels as f64 * ratio * ratio).ceil() as usize))
            })
            .collect();
        let Some(largest) = outputs.iter().map(|(pixels, _)| *pixels).max() else {
            return;
        };
        // Smithay makes no room under `MIN_UPLOAD_ROOM`, and then keeps
        // the limit it had: a nested window shrunk that small asks for that
        // much, to have the limit set and larger buffers made small again.
        let bytes = (largest * 4).max(MIN_UPLOAD_ROOM);
        let limit = outputs.iter().map(|(_, drawn)| drawn).sum::<usize>() * 8;
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        let Some(mut renderer) = backend.renderer() else {
            return;
        };
        let reserved = Reserved {
            context: renderer.context_id(),
            bytes,
            limit,
        };
        // A buffer an upload couldn't grow (its memory couldn't be had) is
        // left empty: made again here, at the next output change, rather
        // than by each larger upload as it comes.
        if self.upload_reserved.as_ref() == Some(&reserved)
            && renderer.shm_upload_least_room() >= bytes
        {
            return;
        }
        let started = Instant::now();
        let made = renderer.reserve_shm_uploads(bytes, limit);
        drop(renderer);
        self.upload_reserves += 1;
        match made {
            Ok(made) => {
                tracing::debug!(
                    target: "pila::frames",
                    bytes,
                    limit,
                    reserved = made,
                    cpu_ms = started.elapsed().as_secs_f64() * 1000.0,
                    "room for uploads"
                );
                // Not made (no GLES 3, or the buffers couldn't be had): the
                // next call tries again.
                self.upload_reserved = made.then_some(reserved);
            }
            Err(err) => {
                tracing::warn!(%err, "no room made for uploads");
                self.upload_reserved = None;
            }
        }
    }
}

/// The least room Smithay makes for uploads (its `shm_upload::MIN_BYTES`,
/// under which uploads skip the buffers). Should Smithay's grow past it,
/// a small output's limit is no longer set and
/// `uploads::an_output_too_small_for_room_still_sets_the_upload_buffers_limit`
/// fails.
const MIN_UPLOAD_ROOM: usize = 256 * 1024;

/// What the upload buffers were last made for (`Pila::reserve_uploads`).
#[derive(Debug, PartialEq)]
pub struct Reserved {
    context: ContextId<GlesTexture>,
    bytes: usize,
    limit: usize,
}

/// Whether a surface of `surface`'s tree shows an shm buffer that has no
/// texture yet on the renderer of `context` (any shm buffer, with `None`).
fn needs_upload(surface: &WlSurface, context: Option<&ContextId<GlesTexture>>) -> bool {
    let needed = Cell::new(false);
    with_surface_tree_downward(
        surface,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| {
            if needed.get() {
                return;
            }
            let Some(state) = states.data_map.get::<RendererSurfaceStateUserData>() else {
                return;
            };
            let state = state.locked();
            needed.set(
                state
                    .buffer()
                    .is_some_and(|buffer| matches!(buffer_type(buffer), Some(BufferType::Shm)))
                    && context.is_none_or(|context| {
                        state.texture::<GlesTexture>(context.clone()).is_none()
                    }),
            );
        },
        |_, _, _| !needed.get(),
    );
    needed.get()
}
