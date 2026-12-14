//! X11 queries for Linux (an X session or XWayland): the focused window's
//! process and the clipboard owner's targets. One connection per thread,
//! dropped after an error so the next call reconnects.

use std::cell::RefCell;
use std::error::Error;
use std::thread;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

/// How long the clipboard owner gets to list its targets.
const TARGETS_TIMEOUT: Duration = Duration::from_millis(100);

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct X11 {
    conn: RustConnection,
    root: Window,
    /// Our invisible window, the requestor of clipboard conversions.
    window: Window,
    active_window: Atom,
    wm_pid: Atom,
    clipboard: Atom,
    targets: Atom,
    /// Property on `window` the owner writes the target list into.
    reply: Atom,
}

impl X11 {
    fn connect() -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let window = conn.generate_id()?;
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new(),
        )?;
        let atom = |name: &str| -> Result<Atom> {
            Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        let x11 = Self {
            root,
            window,
            active_window: atom("_NET_ACTIVE_WINDOW")?,
            wm_pid: atom("_NET_WM_PID")?,
            clipboard: atom("CLIPBOARD")?,
            targets: atom("TARGETS")?,
            reply: atom("KHAPUN_TARGETS")?,
            conn,
        };
        x11.conn.flush()?;
        Ok(x11)
    }

    /// The first 32-bit value of `property` on `window`; `None` when unset
    /// or the window is gone.
    fn first_u32(&self, window: Window, property: Atom, kind: AtomEnum) -> Result<Option<u32>> {
        match self
            .conn
            .get_property(false, window, property, kind, 0, 1)?
            .reply()
        {
            Ok(reply) => Ok(reply.value32().and_then(|mut values| values.next())),
            Err(ReplyError::X11Error(_)) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn active_window_pid(&self) -> Result<Option<u32>> {
        let window = self.first_u32(self.root, self.active_window, AtomEnum::WINDOW)?;
        match window {
            Some(window) if window != x11rb::NONE => {
                self.first_u32(window, self.wm_pid, AtomEnum::CARDINAL)
            }
            _ => Ok(None),
        }
    }

    /// Whether the clipboard owner offers `target`; `None` when it did not
    /// answer in time. No owner counts as "no".
    fn clipboard_has_target(&self, target: &str) -> Result<Option<bool>> {
        let wanted = self
            .conn
            .intern_atom(false, target.as_bytes())?
            .reply()?
            .atom;
        self.conn.convert_selection(
            self.window,
            self.clipboard,
            self.targets,
            self.reply,
            x11rb::CURRENT_TIME,
        )?;
        self.conn.flush()?;
        let deadline = Instant::now() + TARGETS_TIMEOUT;
        loop {
            while let Some(event) = self.conn.poll_for_event()? {
                let Event::SelectionNotify(notify) = event else {
                    continue;
                };
                if notify.requestor != self.window || notify.selection != self.clipboard {
                    continue;
                }
                if notify.property == x11rb::NONE {
                    return Ok(Some(false));
                }
                let reply = self
                    .conn
                    .get_property(true, self.window, self.reply, AtomEnum::ANY, 0, 4096)?
                    .reply()?;
                let found = reply
                    .value32()
                    .is_some_and(|mut atoms| atoms.any(|atom| atom == wanted));
                return Ok(Some(found));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

thread_local! {
    static CONNECTION: RefCell<Option<X11>> = const { RefCell::new(None) };
}

/// Run `query` on this thread's connection, connecting first if needed.
fn with_connection<T>(query: impl FnOnce(&X11) -> Result<Option<T>>) -> Option<T> {
    CONNECTION.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            *slot = X11::connect().ok();
        }
        let result = query(slot.as_ref()?);
        if result.is_err() {
            *slot = None;
        }
        result.ok().flatten()
    })
}

/// Process id of the focused window (`_NET_ACTIVE_WINDOW` → `_NET_WM_PID`).
pub fn active_window_pid() -> Option<u32> {
    with_connection(X11::active_window_pid)
}

/// Whether the clipboard owner lists `target` among its TARGETS; `None`
/// when X11 is unavailable or the owner did not answer in time.
pub fn clipboard_has_target(target: &str) -> Option<bool> {
    with_connection(|x11| x11.clipboard_has_target(target))
}
