//! Windows go back to a monitor plugged in (or turned on) again: those its
//! going moved onto another (`Pila::fixup_windows`) are noted with where
//! they were on it (`Pila::note_windows_leaving`) and where they were put
//! (`Pila::note_windows_placed`). When an output of that name is back
//! (`Pila::refresh_output_heads`), each one still where it was put goes back
//! where it was on it, a maximized one maximized there, and its restored
//! place with it (`Pila::bring_windows_back`). One moved meanwhile stays
//! where it was moved: the user put it there.

use std::cell::RefCell;

use smithay::{
    desktop::{Space, Window},
    output::Output,
    utils::{Logical, Point, Rectangle},
};
use tracing::debug;

use crate::{fill::RestoreGeometry, state::Pila};

/// Where a window was on the output that went, and where it was put.
#[derive(Debug, Clone)]
struct Left {
    output: String,
    /// Its place and its restored place, relative to that output.
    at: Point<i32, Logical>,
    restore_at: Option<Point<i32, Logical>>,
    /// The output it was put on and its place there, once put.
    placed: Option<(String, Point<i32, Logical>)>,
}

#[derive(Debug, Default)]
struct LeftOutput(RefCell<Option<Left>>);

fn left(window: &Window) -> &LeftOutput {
    window.user_data().get_or_insert(LeftOutput::default)
}

/// An output's place in the layout, as the `Space` has it (also for one
/// just taken out of it).
fn output_rect(output: &Output) -> Option<Rectangle<i32, Logical>> {
    let mode = output.current_mode()?;
    let size = output
        .current_transform()
        .transform_size(mode.size)
        .to_f64()
        .to_logical(output.current_scale().fractional_scale())
        .to_i32_ceil();
    Some(Rectangle::new(output.current_location(), size))
}

/// Whether a rectangle is (partly) on one of the `Space`'s outputs.
pub(crate) fn on_an_output(space: &Space<Window>, rect: Rectangle<i32, Logical>) -> bool {
    space
        .outputs()
        .filter_map(|o| space.output_geometry(o))
        .any(|geo| geo.overlaps(rect))
}

/// Whether `window` was just noted as leaving an output and not put
/// anywhere yet: `fixup_windows` moves it, even with a sliver of it on
/// another output.
pub(crate) fn just_left(window: &Window) -> bool {
    window
        .user_data()
        .get::<LeftOutput>()
        .is_some_and(|left| left.0.borrow().as_ref().is_some_and(|n| n.placed.is_none()))
}

fn area(rect: Option<Rectangle<i32, Logical>>) -> i64 {
    rect.map_or(0, |r| i64::from(r.size.w) * i64::from(r.size.h))
}

impl Pila {
    /// `output` was taken out of the `Space`: note the windows that were
    /// mostly on it (more of it there than on any output left: a sliver
    /// elsewhere doesn't keep it where it is), which `fixup_windows` moves
    /// next, and where they were on it.
    pub(crate) fn note_windows_leaving(&mut self, output: &Output) {
        let Some(gone) = output_rect(output) else {
            return;
        };
        for window in self.space.elements() {
            let Some(geo) = self.space.element_geometry(window) else {
                continue;
            };
            let on_gone = area(geo.intersection(gone));
            let elsewhere = self
                .space
                .outputs()
                .filter_map(|o| self.space.output_geometry(o))
                .map(|o| area(geo.intersection(o)))
                .max()
                .unwrap_or(0);
            if on_gone == 0 || elsewhere >= on_gone {
                continue;
            }
            let restore_at = window
                .user_data()
                .get::<RestoreGeometry>()
                .and_then(|r| *r.0.borrow())
                .map(|r| r.loc - gone.loc);
            *left(window).0.borrow_mut() = Some(Left {
                output: output.name(),
                at: self.space.element_location(window).unwrap_or(geo.loc) - gone.loc,
                restore_at,
                placed: None,
            });
        }
    }

    /// After `fixup_windows`: note where each window just noted was put.
    pub(crate) fn note_windows_placed(&mut self) {
        for window in self.space.elements() {
            let mut note = left(window).0.borrow_mut();
            let Some(note) = note.as_mut().filter(|n| n.placed.is_none()) else {
                continue;
            };
            note.placed = self.place_on_output(window);
        }
    }

    /// The output a window is mostly on and its place relative to it.
    fn place_on_output(&self, window: &Window) -> Option<(String, Point<i32, Logical>)> {
        let loc = self.space.element_location(window)?;
        let geo = self.space.element_geometry(window)?;
        let output = self
            .space
            .outputs()
            .filter_map(|o| {
                let area = self.space.output_geometry(o)?.intersection(geo)?;
                Some((o, area.size.w * area.size.h))
            })
            .max_by_key(|(_, area)| *area)?
            .0;
        let origin = self.space.output_geometry(output)?.loc;
        Some((output.name(), loc - origin))
    }

    /// Outputs came (or changed): windows noted as having left one of
    /// them go back, if still where they were put.
    pub(crate) fn bring_windows_back(&mut self) {
        let windows: Vec<Window> = self.space.elements().cloned().collect();
        let mut moved = false;
        for window in windows {
            let Some(note) = left(&window).0.borrow().clone() else {
                continue;
            };
            let Some(home) = self
                .space
                .outputs()
                .find(|o| o.name() == note.output)
                .and_then(|o| self.space.output_geometry(o))
            else {
                continue;
            };
            left(&window).0.borrow_mut().take();
            if note.placed.is_none() || self.place_on_output(&window) != note.placed {
                continue;
            }
            debug!(output = note.output, "a window back on its output");
            self.map_window(window.clone(), home.loc + note.at, false);
            if let (Some(restore), Some(at)) =
                (window.user_data().get::<RestoreGeometry>(), note.restore_at)
            {
                if let Some(rect) = restore.0.borrow_mut().as_mut() {
                    rect.loc = home.loc + at;
                }
            }
            self.keep_transients_above(&window);
            self.x11_window_moved(&window);
            moved = true;
        }
        if moved {
            // Maximized, fullscreen and snapped ones fill their output again.
            self.refit_to_usable_area();
        }
    }
}
