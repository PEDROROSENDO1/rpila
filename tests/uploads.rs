//! Clients' shm buffers are copied to the GPU at their commits, not in the
//! frame that shows them (`upload.rs`), and only when a frame will show them:
//! `early_uploads` in the state counts those commits.

mod common;

use std::time::Duration;

use common::client::Window;
use common::*;

fn early_uploads(state: &Value) -> u64 {
    state["early_uploads"].as_u64().expect("early_uploads")
}

/// A window "a" shown and settled, its first frames drawn.
fn one_window() -> (TestPila, Client, Window) {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(400, 300).create();
    pila.wait_focus("a");
    client.roundtrip();
    pila.settle();
    (pila, client, window)
}

#[test]
fn a_shown_windows_new_buffer_is_uploaded_at_its_commit() {
    let (mut pila, client, window) = one_window();
    let before = early_uploads(&pila.settle());
    client.draw(window, None);
    client.roundtrip();
    pila.wait("the buffer uploaded at its commit", |s| {
        early_uploads(s) == before + 1
    });
}

#[test]
fn a_minimized_windows_buffer_isnt_uploaded_until_shown() {
    let (mut pila, client, window) = one_window();
    pila.combo("Super+n");
    pila.wait("minimized", |s| {
        window_in(s, "a").unwrap()["minimized"] == true
    });
    let before = early_uploads(&pila.settle());
    client.draw(window, None);
    client.roundtrip();
    pila.stays(
        "no upload for a window shown nowhere",
        Duration::from_millis(300),
        |s| early_uploads(s) == before,
    );
}

#[test]
fn a_window_on_another_workspace_isnt_uploaded() {
    let (mut pila, client, window) = one_window();
    pila.combo("Super+2");
    pila.wait("on workspace 2", |s| s["workspace"] == 2);
    let before = early_uploads(&pila.settle());
    client.draw(window, None);
    client.roundtrip();
    pila.stays(
        "no upload for a window on another workspace",
        Duration::from_millis(300),
        |s| early_uploads(s) == before,
    );
}

#[test]
fn commits_faster_than_frames_are_uploaded_once_between_frames() {
    let (mut pila, client, window) = one_window();
    let before = early_uploads(&pila.settle());
    client.draw_times(window, 3);
    client.roundtrip();
    let after = pila.settle();
    assert_eq!(
        early_uploads(&after),
        before + 1,
        "three commits with no frame between them were uploaded more than once"
    );
}

#[test]
fn a_window_behind_the_lock_screen_isnt_uploaded() {
    let (mut pila, apps, window) = one_window();
    let locker = pila.client();
    let lock = locker.lock_session();
    let surf = locker.lock_surface(&lock, "HEADLESS-1", [10, 20, 30, 255]);
    locker.wait_surface_configured(surf);
    locker.wait_logged("lock", "Locked");
    locker.roundtrip();
    pila.wait("locked", |s| {
        s["locked"] == true && s["lock_pending"] == false
    });
    let before = early_uploads(&pila.settle());
    apps.draw(window, None);
    apps.roundtrip();
    pila.stays(
        "no upload for a window behind the lock",
        Duration::from_millis(300),
        |s| early_uploads(s) == before,
    );
}

/// A buffer's damage alone reaches its texture, each rectangle in its place:
/// large ones go through the renderer's pixel unpack buffers (Pila's
/// Smithay), packed one after another with rows shorter
/// than the buffer's. What the client drew outside the damage stays unseen.
#[test]
fn only_a_buffers_damage_is_uploaded_each_rectangle_in_its_place() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client
        .window("a")
        .size(1000, 700)
        .color([0xff, 0x20, 0x40, 0x60])
        .create();
    pila.wait_focus("a");
    client.roundtrip();
    pila.settle();
    let (x, y, ..) = rect(&pila.window("a")["geometry"]);
    let before = [0x20, 0x40, 0x60, 0xff];
    pila.wait_pixel((x + 500) as f64, (y + 350) as f64, before);
    // 600x400 and 300x200 pixels: about 1.2 MB, rows of 2400 and 1200
    // bytes in a buffer whose rows are 4000.
    let damage = [(100, 50, 600, 400), (650, 480, 300, 200)];
    client.draw_damaged(window, &damage, [0x10, 0xe0, 0x10]);
    client.roundtrip();
    // Buffer pixel (px, py) at its place on the output (scale 1).
    let at = |px: i32, py: i32| ((x + px as i64) as f64, (y + py as i64) as f64);
    for (dx, dy, dw, dh) in damage {
        let corners = [
            (dx, dy),
            (dx + dw - 1, dy),
            (dx + dw / 2, dy + dh / 2),
            (dx, dy + dh - 1),
            (dx + dw - 1, dy + dh - 1),
        ];
        for (px, py) in corners {
            let (gx, gy) = at(px, py);
            pila.wait_pixel(gx, gy, common::client::damaged_pixel(px, py));
        }
        // Just outside: what was there before, not what the client drew.
        for (px, py) in [(dx - 1, dy), (dx, dy - 1), (dx + dw, dy + dh - 1)] {
            let (gx, gy) = at(px, py);
            assert_eq!(pila.pixel(gx, gy), before, "buffer pixel {px},{py}");
        }
    }
    for (px, py) in [(900, 20), (20, 650)] {
        let (gx, gy) = at(px, py);
        assert_eq!(pila.pixel(gx, gy), before, "buffer pixel {px},{py}");
    }
}

fn upload_room(state: &Value) -> u64 {
    state["upload_room"].as_u64().expect("upload_room")
}

/// A buffer larger than every output together is copied without the
/// renderer's pixel unpack buffers (Pila's Smithay), in strips: they'd grow
/// to its size and keep it for good, after its client is gone, and a client
/// can make one of a gigabyte or more.
#[test]
fn a_buffer_larger_than_the_outputs_isnt_kept_for_uploads() {
    let mut pila = TestPila::start();
    let reserved = upload_room(&pila.settle());
    assert!(reserved > 0, "no room made for uploads");
    let client = pila.client();
    // 12 MB, where the 1280x800 output takes 4 MB, 8 at 8 bytes a pixel.
    client
        .window("big")
        .size(2000, 1500)
        .color([0xff, 0x20, 0x40, 0x60])
        .create();
    pila.wait_focus("big");
    client.roundtrip();
    let (x, y, ..) = rect(&pila.window("big")["geometry"]);
    pila.wait_pixel(
        (x.max(0) + 10) as f64,
        (y.max(0) + 10) as f64,
        [0x20, 0x40, 0x60, 0xff],
    );
    assert_eq!(
        upload_room(&pila.settle()),
        reserved,
        "the upload buffers grew for a buffer larger than the outputs"
    );
}

/// A window across two outputs is no larger than them together: its copies
/// still go through the upload buffers, which grow for it.
#[test]
fn a_window_across_two_outputs_still_uploads_through_the_buffers() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Default::default()
    });
    let reserved = upload_room(&pila.settle());
    let client = pila.client();
    // 7.7 MB: more than one output's 4 MB, less than both at 8 bytes.
    client
        .window("wide")
        .size(2400, 800)
        .color([0xff, 0x20, 0x40, 0x60])
        .create();
    pila.wait_focus("wide");
    client.roundtrip();
    let (x, y, ..) = rect(&pila.window("wide")["geometry"]);
    pila.wait_pixel(
        (x.max(0) + 10) as f64,
        (y.max(0) + 10) as f64,
        [0x20, 0x40, 0x60, 0xff],
    );
    pila.wait("the upload buffers grown for the window", |s| {
        upload_room(s) > reserved
    });
}

/// With fewer outputs, upload buffers grown past what they'd take now are
/// made the size of the largest output again, not kept.
#[test]
fn upload_buffers_grown_for_an_output_gone_shrink_again() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Default::default()
    });
    let reserved = upload_room(&pila.settle());
    let client = pila.client();
    // 10.2 MB: within both outputs at 8 bytes a pixel, past one.
    client
        .window("wide")
        .size(2560, 1000)
        .color([0xff, 0x20, 0x40, 0x60])
        .create();
    pila.wait_focus("wide");
    client.roundtrip();
    pila.wait("the upload buffers grown for the window", |s| {
        upload_room(s) > reserved
    });
    pila.write_config("[[output]]\nname = \"B\"\nenabled = false\n");
    pila.wait("B off", |s| s["outputs"][1]["enabled"] == false);
    pila.wait("the upload buffers back to one output's size", |s| {
        upload_room(s) == reserved
    });
}

/// On a fractional scale the room made ahead is the output's own pixels,
/// which most clients (those with fractional-scale-v1) draw at, not the
/// 2.56 times as many at 1.25 of those that draw at the integer scale
/// above: that room would be kept for good (two 85 MB buffers for a
/// 3840x2160 panel), for everyone.
#[test]
fn the_room_made_ahead_on_a_fractional_scale_is_the_outputs_own_pixels() {
    let mut pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 1.25\n");
    let state = pila.settle();
    assert_eq!(upload_room(&state), 2 * 1280 * 800 * 4);
    // Each of the two buffers holds the output's pixels: what
    // `reserve_uploads` compares with the room made, to make an emptied one
    // again.
    assert_eq!(state["upload_least_room"].as_u64(), Some(1280 * 800 * 4));
}

/// A client that knows only integer scales draws a maximized window on a
/// 1280x800 output at scale 1.25 (1024x640 logical) at scale 2: a 2048x1280
/// buffer, 2.56 times the output's pixels. Its copies still go through the
/// upload buffers, which grow for it: the room made ahead is the output's
/// own pixels, which most clients draw at, so each of its first two copies
/// grows one of the two. (The test client draws at scale 1, a buffer of
/// that size.)
#[test]
fn a_window_drawn_at_the_scale_above_a_fractional_one_uploads_through_the_buffers() {
    let mut pila = TestPila::with_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 1.25\n");
    let reserved = upload_room(&pila.settle());
    let client = pila.client();
    let window = client
        .window("scaled")
        .size(2048, 1280)
        .color([0xff, 0x20, 0x40, 0x60])
        .create();
    pila.wait_focus("scaled");
    client.roundtrip();
    pila.wait("the upload buffers grown for the window", |s| {
        upload_room(s) > reserved
    });
    // The two buffers take turns: the next whole-buffer copy grows the
    // other one, and both then hold the window's buffer.
    let before = early_uploads(&pila.settle());
    client.draw(window, Some((2048, 1280)));
    client.roundtrip();
    pila.wait("the next copy uploaded", |s| early_uploads(s) > before);
    pila.wait("both upload buffers grown for the window", |s| {
        upload_room(s) == 2 * 2048 * 1280 * 4
    });
}

/// Unplugged, an output's pixels leave the upload buffers' limit as an
/// output turned off does: buffers grown past what they'd take now are made
/// the size of the largest output again.
#[test]
fn upload_buffers_grown_for_an_unplugged_output_shrink_again() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:1280x800".into()),
        ..Default::default()
    });
    let reserved = upload_room(&pila.settle());
    let client = pila.client();
    // 10.2 MB: within both outputs at 8 bytes a pixel, past one.
    client
        .window("wide")
        .size(2560, 1000)
        .color([0xff, 0x20, 0x40, 0x60])
        .create();
    pila.wait_focus("wide");
    client.roundtrip();
    pila.wait("the upload buffers grown for the window", |s| {
        upload_room(s) > reserved
    });
    pila.request(json!({ "cmd": "output_remove", "name": "B" }));
    pila.wait("the upload buffers back to one output's size", |s| {
        upload_room(s) == reserved
    });
}

/// A scale changed while running moves the limit too: at scale 1 a
/// 2400x1600 buffer is past the 1280x800 output's 8 bytes a pixel and is
/// copied in strips, the buffers as they were; at 1.25, whose clients
/// without fractional-scale-v1 draw at 2, its copies go through the upload
/// buffers, which grow for it.
#[test]
fn a_scale_changed_while_running_moves_the_upload_buffers_limit() {
    let mut pila = TestPila::start();
    let state = pila.settle();
    let reserved = upload_room(&state);
    let before = early_uploads(&state);
    let client = pila.client();
    let window = client
        .window("big")
        .size(2400, 1600)
        .color([0xff, 0x20, 0x40, 0x60])
        .create();
    pila.wait_focus("big");
    client.roundtrip();
    pila.wait("the window's buffer uploaded", |s| {
        early_uploads(s) > before
    });
    assert_eq!(
        upload_room(&pila.settle()),
        reserved,
        "at scale 1 the upload buffers grew for a buffer past the limit"
    );
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\nscale = 1.25\n");
    pila.wait("scale 1.25", |s| s["outputs"][0]["scale"] == 1.25);
    let rescaled = upload_room(&pila.settle());
    client.draw(window, None);
    client.roundtrip();
    pila.wait("the upload buffers grown for the window", |s| {
        upload_room(s) > rescaled
    });
}

/// An output too small for Smithay to make room for (a nested window shrunk
/// to 200x200: under 256 KiB) still sets the limit, and buffers grown past
/// it are made small again: a 6.4 MB buffer is then copied in strips.
#[test]
fn an_output_too_small_for_room_still_sets_the_upload_buffers_limit() {
    let mut pila = TestPila::start_with(Options {
        outputs: Some("A:1280x800,B:200x200".into()),
        ..Default::default()
    });
    let reserved = upload_room(&pila.settle());
    pila.request(json!({ "cmd": "output_remove", "name": "A" }));
    pila.wait("A gone", |s| {
        s["outputs"].as_array().is_some_and(|o| o.len() == 1)
    });
    let small = upload_room(&pila.settle());
    assert!(small < reserved, "the upload buffers kept the size of A");
    let before = early_uploads(&pila.settle());
    let client = pila.client();
    client
        .window("big")
        .size(1600, 1000)
        .color([0xff, 0x20, 0x40, 0x60])
        .create();
    pila.wait_focus("big");
    client.roundtrip();
    pila.wait("the window's buffer uploaded", |s| {
        early_uploads(s) > before
    });
    assert_eq!(
        upload_room(&pila.settle()),
        small,
        "the upload buffers grew past a 200x200 output's limit"
    );
}

/// Output settings applied again with nothing that moves the room or limit
/// (an output moved) don't make room anew, which waits for the GPU on the
/// event loop.
#[test]
fn output_settings_that_leave_the_room_as_it_was_make_no_room_anew() {
    let mut pila = TestPila::start();
    let reserves = pila.settle()["upload_reserves"]
        .as_u64()
        .expect("upload_reserves");
    assert!(reserves > 0, "no room made for uploads");
    pila.write_config("[[output]]\nname = \"HEADLESS-1\"\nposition = [100, 0]\n");
    pila.wait("the output moved", |s| {
        rect(&s["outputs"][0]["geometry"]).0 == 100
    });
    assert_eq!(
        pila.settle()["upload_reserves"].as_u64(),
        Some(reserves),
        "room made again for the same outputs"
    );
}
