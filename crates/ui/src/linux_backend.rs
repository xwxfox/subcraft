//! Linux display backend choice: Wayland (winit's default when `WAYLAND_DISPLAY` is set) or X11
//! through XWayland (issue #82).
//!
//! winit 0.30 has no `zwp_tablet_v2` support, so on a Wayland compositor that does not emulate
//! a mouse for tablet tools (Niri, some wlroots setups) a pen moves the compositor's cursor but
//! SubCraft never receives a single event: no clicks, no painting. Under XWayland the same pen is
//! an XInput pointer and works. `SUBCRAFT_X11=1` or `--x11` asks winit for the X11 backend; it
//! is only honoured when an X server is reachable (`DISPLAY` set), so the request can never
//! turn a working Wayland start into a failed one.
//!
//! Touchscreens do not need the pen workaround: native Wayland receives fingers as `wl_touch`
//! through winit (`wp` seat touch capability), and the X11 backend (native or XWayland) through
//! XInput2 `XI_Touch*` events. The diagnostics below say which path is active and what to try if
//! no touch arrives.
//!
//! winit 0.30 removed the `WINIT_UNIX_BACKEND` environment variable; this replaces it.

/// Environment variable that requests the X11 backend (`1`, `true`).
pub const ENV: &str = "SUBCRAFT_X11";

/// Outcome of the backend decision, logged to `startup.log`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    /// Nothing requested: winit picks (Wayland when `WAYLAND_DISPLAY` is set, else X11).
    Default,
    /// X11 requested and an X server is reachable: force the X11 backend.
    ForceX11,
    /// X11 requested but `DISPLAY` is empty: ignored with a warning (XWayland is not running).
    NoXServer,
}

/// Where touchscreen fingers are expected to arrive on Linux.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TouchPath {
    /// winit's Wayland backend: `wl_touch` on the seat that advertises the touch capability.
    WaylandWlTouch,
    /// winit's X11 backend running on XWayland: XInput2 `XI_Touch*` events.
    XWaylandXInput2,
    /// winit's X11 backend on a native X server: XInput2 `XI_Touch*` events.
    X11XInput2,
    /// No display server is visible (`WAYLAND_DISPLAY` and `DISPLAY` are unset).
    NoDisplay,
}

/// Whether `value` of [`ENV`] asks for X11.
pub fn env_requests_x11(value: Option<&str>) -> bool {
    value.is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// Decide from the request (`--x11` or the environment variable) and the `DISPLAY` variable.
pub fn decide(requested: bool, display: Option<&str>) -> Decision {
    if !requested { return Decision::Default; }
    if display.is_some_and(|d| !d.is_empty()) { Decision::ForceX11 } else { Decision::NoXServer }
}

/// Decision for this process: `flag` is `--x11`.
pub fn current(flag: bool) -> Decision {
    let env = std::env::var(ENV).ok();
    decide(flag || env_requests_x11(env.as_deref()), std::env::var("DISPLAY").ok().as_deref())
}

/// Whether this process runs on a Wayland session (where pen tablets need the X11 workaround).
pub fn on_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

/// Expected touch path for a backend decision and session variables (pure, for tests and logs).
pub fn touch_path(decision: Decision, wayland: bool, display: Option<&str>) -> TouchPath {
    let x_server = display.is_some_and(|d| !d.is_empty());
    match decision {
        Decision::ForceX11 if wayland => TouchPath::XWaylandXInput2,
        Decision::ForceX11 if x_server => TouchPath::X11XInput2,
        Decision::ForceX11 => TouchPath::NoDisplay,
        Decision::NoXServer | Decision::Default if wayland => TouchPath::WaylandWlTouch,
        Decision::NoXServer | Decision::Default if x_server => TouchPath::X11XInput2,
        Decision::NoXServer | Decision::Default => TouchPath::NoDisplay,
    }
}

/// One line for the log naming the touch path and what to try when touch does not arrive.
pub fn describe_touch(path: TouchPath) -> &'static str {
    match path {
        TouchPath::WaylandWlTouch => "touch input: Wayland wl_touch through winit (the seat must advertise touch). If touches do not arrive (some niri / wlroots setups), try SUBCRAFT_X11=1 or --x11 for XWayland XInput2 touch; SUBCRAFT_INPUT_LOG=1 logs every touch and pointer event",
        TouchPath::XWaylandXInput2 => "touch input: XWayland XInput2 touch through winit (--x11 is mainly for pen tablets on niri). If touches do not arrive, check that the touchscreen is attached to the XWayland seat (xinput list); SUBCRAFT_INPUT_LOG=1 logs every touch and pointer event",
        TouchPath::X11XInput2 => "touch input: X11 XInput2 touch through winit. If touches do not arrive, check that the touchscreen is mapped to the X server (xinput list); SUBCRAFT_INPUT_LOG=1 logs every touch and pointer event",
        TouchPath::NoDisplay => "touch input: no display server visible (WAYLAND_DISPLAY and DISPLAY are unset)",
    }
}

/// One line for the log explaining the decision and, on Wayland, the tablet workaround.
pub fn describe(decision: Decision) -> String {
    let display = std::env::var("DISPLAY").ok();
    let path = touch_path(decision, on_wayland(), display.as_deref());
    let touch = describe_touch(path);
    match decision {
        Decision::ForceX11 => format!("display backend: X11 requested (SUBCRAFT_X11 / --x11); running as an X11 client (XWayland on Wayland). {touch}"),
        Decision::NoXServer => format!("display backend: X11 requested but DISPLAY is not set (no X server / XWayland); using the default backend. {touch}"),
        Decision::Default if on_wayland() => format!("display backend: Wayland. Pen tablets send no clicks on some Wayland compositors (winit has no tablet protocol support); start with SUBCRAFT_X11=1 or --x11 to run under XWayland instead. {touch}"),
        Decision::Default => format!("display backend: default. {touch}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_value_parsing() {
        assert!(env_requests_x11(Some("1")));
        assert!(env_requests_x11(Some("true")));
        assert!(env_requests_x11(Some("TRUE")));
        assert!(!env_requests_x11(Some("0")));
        assert!(!env_requests_x11(Some("")));
        assert!(!env_requests_x11(None));
    }

    #[test]
    fn x11_is_only_forced_when_an_x_server_is_reachable() {
        assert_eq!(decide(false, Some(":0")), Decision::Default);
        assert_eq!(decide(false, None), Decision::Default);
        assert_eq!(decide(true, Some(":0")), Decision::ForceX11);
        assert_eq!(decide(true, Some(":1")), Decision::ForceX11);
        assert_eq!(decide(true, Some("")), Decision::NoXServer, "an empty DISPLAY is no X server");
        assert_eq!(decide(true, None), Decision::NoXServer);
    }

    #[test]
    fn descriptions_name_the_switch() {
        assert!(describe(Decision::ForceX11).contains("XWayland"));
        assert!(describe(Decision::NoXServer).contains("DISPLAY"));
    }

    #[test]
    fn touch_path_follows_the_actual_backend() {
        assert_eq!(touch_path(Decision::Default, true, Some(":0")), TouchPath::WaylandWlTouch);
        assert_eq!(touch_path(Decision::Default, true, None), TouchPath::WaylandWlTouch);
        assert_eq!(touch_path(Decision::Default, false, Some(":0")), TouchPath::X11XInput2);
        assert_eq!(touch_path(Decision::Default, false, Some("")), TouchPath::NoDisplay);
        assert_eq!(touch_path(Decision::ForceX11, true, Some(":0")), TouchPath::XWaylandXInput2);
        assert_eq!(touch_path(Decision::ForceX11, false, Some(":1")), TouchPath::X11XInput2);
        assert_eq!(touch_path(Decision::ForceX11, false, None), TouchPath::NoDisplay, "never reached after lib chooses the fallback");
        assert_eq!(touch_path(Decision::NoXServer, true, Some("")), TouchPath::WaylandWlTouch);
    }

    #[test]
    fn touch_descriptions_name_the_path_and_the_next_step() {
        let wayland = describe_touch(TouchPath::WaylandWlTouch);
        assert!(wayland.contains("wl_touch") && wayland.contains("SUBCRAFT_X11") && wayland.contains("niri"));
        let xwayland = describe_touch(TouchPath::XWaylandXInput2);
        assert!(xwayland.contains("XInput2") && xwayland.contains("xinput list") && xwayland.contains("pen tablets"));
        let x11 = describe_touch(TouchPath::X11XInput2);
        assert!(x11.contains("XInput2") && x11.contains("xinput list"));
        let none = describe_touch(TouchPath::NoDisplay);
        assert!(none.contains("WAYLAND_DISPLAY") && none.contains("DISPLAY"));
        for path in [TouchPath::WaylandWlTouch, TouchPath::XWaylandXInput2, TouchPath::X11XInput2, TouchPath::NoDisplay] {
            assert!(describe_touch(path).contains("SUBCRAFT_INPUT_LOG") || path == TouchPath::NoDisplay);
        }
        assert!(describe(Decision::Default).contains("touch input:"));
    }
}
