//! The only unsafe code of the player: libmpv's client API with owned types.
//!
//! The `libmpv2` crate is not used because it drops the playlist entry of the start and end events. Without it a
//! late event of the previous song could be taken for one of the current song.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_int, c_void};
use std::ptr::{self, NonNull};
use std::sync::Mutex;

use libmpv2_sys as sys;

/// An error code of libmpv, always negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Code(pub i32);

impl Code {
    pub const INVALID: Self = Self(sys::mpv_error_MPV_ERROR_INVALID_PARAMETER);
    pub const NO_PLAYER: Self = Self(sys::mpv_error_MPV_ERROR_UNINITIALIZED);
    const NO_OPTION: Self = Self(sys::mpv_error_MPV_ERROR_OPTION_NOT_FOUND);

    pub fn text(self) -> String {
        // SAFETY: mpv answers a static string for every number.
        unsafe { CStr::from_ptr(sys::mpv_error_string(self.0)) }
            .to_string_lossy()
            .into_owned()
    }
}

fn check(code: c_int) -> Result<(), Code> {
    if code < 0 { Err(Code(code)) } else { Ok(()) }
}

fn text(value: &str) -> Result<CString, Code> {
    CString::new(value).map_err(|_| Code::INVALID)
}

pub enum RawEvent {
    Start { entry: i64 },
    Loaded,
    Restarted,
    End { entry: i64, reason: u32, error: i32 },
    Flag { id: u64, on: bool },
    Shutdown,
    Other,
}

pub struct Handle {
    ctx: NonNull<sys::mpv_handle>,
    /// libmpv allows one thread at a time in `mpv_wait_event`, and its answer is valid until the next call.
    waiting: Mutex<()>,
}

// SAFETY: libmpv's client API may be called from any thread, except for `mpv_wait_event`, behind `waiting`.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Handle {
    /// `extras`: what this libmpv may have been built without, and then there is nothing to set.
    pub fn new(options: &[(&str, &str)], extras: &[(&str, &str)]) -> Result<Self, Code> {
        // SAFETY: a static string. GTK adopts the locale of the system when it starts, and with a decimal comma
        // libmpv refuses to be created. On Windows nobody does.
        #[cfg(unix)]
        unsafe {
            libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr())
        };
        // SAFETY: no arguments. From here on `Drop` destroys it.
        let ctx = NonNull::new(unsafe { sys::mpv_create() }).ok_or(Code::NO_PLAYER)?;
        let handle = Self {
            ctx,
            waiting: Mutex::new(()),
        };
        let set = |name: &str, value: &str| {
            let (name, value) = (text(name)?, text(value)?);
            // SAFETY: both strings outlive the call, which copies them.
            check(unsafe {
                sys::mpv_set_option_string(ctx.as_ptr(), name.as_ptr(), value.as_ptr())
            })
        };
        for (name, value) in extras {
            set(name, value).or_else(|e| if e == Code::NO_OPTION { Ok(()) } else { Err(e) })?;
        }
        for (name, value) in options {
            set(name, value)?;
        }
        // SAFETY: created above and not initialised yet.
        check(unsafe { sys::mpv_initialize(ctx.as_ptr()) })?;
        Ok(handle)
    }

    pub fn command(&self, args: &[&str]) -> Result<(), Code> {
        let args = args
            .iter()
            .map(|a| text(a))
            .collect::<Result<Vec<_>, _>>()?;
        let mut raw: Vec<_> = args.iter().map(|a| a.as_ptr()).collect();
        raw.push(ptr::null());
        // SAFETY: a list of strings that ends in null and outlives the call.
        check(unsafe { sys::mpv_command(self.ctx.as_ptr(), raw.as_mut_ptr()) })
    }

    /// `loadfile` with named arguments: their positions changed in mpv 0.38. Answers the playlist entry.
    pub fn load(&self, url: &str, flags: &str, options: &[(&str, String)]) -> Result<i64, Code> {
        let mut per_file = Map::default();
        for (name, value) in options {
            per_file.push(name, Value::Text(text(value)?))?;
        }
        let mut args = Map::default();
        args.push("name", Value::Text(text("loadfile")?))?;
        args.push("url", Value::Text(text(url)?))?;
        args.push("flags", Value::Text(text(flags)?))?;
        args.push("options", Value::Map(per_file))?;
        let mut result = none();
        args.with_node(|node| {
            // SAFETY: the node and all it points to live during the call, and mpv only reads them.
            check(unsafe { sys::mpv_command_node(self.ctx.as_ptr(), node, &mut result) })
        })?;
        let entry = entry_of(&result);
        // SAFETY: filled by mpv above, and freed once.
        unsafe { sys::mpv_free_node_contents(&mut result) };
        entry.ok_or(Code::INVALID)
    }

    pub fn set_flag(&self, name: &str, on: bool) -> Result<(), Code> {
        let name = text(name)?;
        let mut value = c_int::from(on);
        // SAFETY: MPV_FORMAT_FLAG is an int, copied during the call.
        check(unsafe {
            sys::mpv_set_property(
                self.ctx.as_ptr(),
                name.as_ptr(),
                sys::mpv_format_MPV_FORMAT_FLAG,
                (&raw mut value).cast::<c_void>(),
            )
        })
    }

    pub fn set_number(&self, name: &str, mut value: f64) -> Result<(), Code> {
        let name = text(name)?;
        // SAFETY: MPV_FORMAT_DOUBLE is a double, copied during the call.
        check(unsafe {
            sys::mpv_set_property(
                self.ctx.as_ptr(),
                name.as_ptr(),
                sys::mpv_format_MPV_FORMAT_DOUBLE,
                (&raw mut value).cast::<c_void>(),
            )
        })
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        let mut value = 0.0f64;
        self.read(name, sys::mpv_format_MPV_FORMAT_DOUBLE, &mut value)?;
        Some(value)
    }

    pub fn integer(&self, name: &str) -> Option<i64> {
        let mut value = 0i64;
        self.read(name, sys::mpv_format_MPV_FORMAT_INT64, &mut value)?;
        Some(value)
    }

    fn read<T>(&self, name: &str, format: sys::mpv_format, value: &mut T) -> Option<()> {
        let name = text(name).ok()?;
        // SAFETY: private, and each caller above gives the type of its format.
        let code = unsafe {
            sys::mpv_get_property(
                self.ctx.as_ptr(),
                name.as_ptr(),
                format,
                ptr::from_mut(value).cast::<c_void>(),
            )
        };
        check(code).ok()
    }

    pub fn observe_flag(&self, name: &str, id: u64) -> Result<(), Code> {
        let name = text(name)?;
        // SAFETY: the name is copied.
        check(unsafe {
            sys::mpv_observe_property(
                self.ctx.as_ptr(),
                id,
                name.as_ptr(),
                sys::mpv_format_MPV_FORMAT_FLAG,
            )
        })
    }

    pub fn wait(&self, seconds: f64) -> Option<RawEvent> {
        let _one = self.waiting.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the event and its data are valid until the next call, which `_one` keeps away. The data has the
        // type libmpv documents for each event.
        unsafe {
            let event = *sys::mpv_wait_event(self.ctx.as_ptr(), seconds);
            Some(match event.event_id {
                sys::mpv_event_id_MPV_EVENT_NONE => return None,
                sys::mpv_event_id_MPV_EVENT_SHUTDOWN => RawEvent::Shutdown,
                sys::mpv_event_id_MPV_EVENT_START_FILE => RawEvent::Start {
                    entry: (*event.data.cast::<sys::mpv_event_start_file>()).playlist_entry_id,
                },
                sys::mpv_event_id_MPV_EVENT_FILE_LOADED => RawEvent::Loaded,
                sys::mpv_event_id_MPV_EVENT_PLAYBACK_RESTART => RawEvent::Restarted,
                sys::mpv_event_id_MPV_EVENT_END_FILE => {
                    let end = *event.data.cast::<sys::mpv_event_end_file>();
                    RawEvent::End {
                        entry: end.playlist_entry_id,
                        reason: end.reason,
                        error: end.error,
                    }
                }
                sys::mpv_event_id_MPV_EVENT_PROPERTY_CHANGE => {
                    let property = *event.data.cast::<sys::mpv_event_property>();
                    if property.format == sys::mpv_format_MPV_FORMAT_FLAG {
                        RawEvent::Flag {
                            id: event.reply_userdata,
                            on: *property.data.cast::<c_int>() != 0,
                        }
                    } else {
                        RawEvent::Other
                    }
                }
                _ => RawEvent::Other,
            })
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the last use of the handle. It waits until the sound device is released.
        unsafe { sys::mpv_terminate_destroy(self.ctx.as_ptr()) };
    }
}

enum Value {
    Text(CString),
    Map(Map),
}

#[derive(Default)]
struct Map {
    keys: Vec<CString>,
    values: Vec<Value>,
}

impl Map {
    fn push(&mut self, key: &str, value: Value) -> Result<(), Code> {
        self.keys.push(text(key)?);
        self.values.push(value);
        Ok(())
    }

    /// Lends the map as mpv's nodes, which live only during `run`.
    fn with_node<T>(&self, run: impl FnOnce(*mut sys::mpv_node) -> T) -> T {
        let mut inner: Vec<Box<Lists>> = Vec::new();
        let mut top = self.lists(&mut inner);
        run(&mut top.node())
    }

    // Boxed because mpv points into each one, and the list of them moves when it grows.
    #[allow(clippy::vec_box)]
    fn lists(&self, inner: &mut Vec<Box<Lists>>) -> Lists {
        let keys = self.keys.iter().map(|k| k.as_ptr().cast_mut()).collect();
        let values = self
            .values
            .iter()
            .map(|value| match value {
                Value::Text(text) => sys::mpv_node {
                    u: sys::mpv_node__bindgen_ty_1 {
                        string: text.as_ptr().cast_mut(),
                    },
                    format: sys::mpv_format_MPV_FORMAT_STRING,
                },
                Value::Map(map) => {
                    let mut lists = Box::new(map.lists(inner));
                    let node = lists.node();
                    inner.push(lists);
                    node
                }
            })
            .collect();
        Lists {
            keys,
            values,
            list: sys::mpv_node_list {
                num: 0,
                values: ptr::null_mut(),
                keys: ptr::null_mut(),
            },
        }
    }
}

struct Lists {
    keys: Vec<*mut std::ffi::c_char>,
    values: Vec<sys::mpv_node>,
    list: sys::mpv_node_list,
}

impl Lists {
    /// Points into `self`, which must stay where it is while the node is used.
    fn node(&mut self) -> sys::mpv_node {
        self.list = sys::mpv_node_list {
            num: self.values.len() as c_int,
            values: self.values.as_mut_ptr(),
            keys: self.keys.as_mut_ptr(),
        };
        sys::mpv_node {
            u: sys::mpv_node__bindgen_ty_1 {
                list: &mut self.list,
            },
            format: sys::mpv_format_MPV_FORMAT_NODE_MAP,
        }
    }
}

fn none() -> sys::mpv_node {
    sys::mpv_node {
        u: sys::mpv_node__bindgen_ty_1 { int64: 0 },
        format: sys::mpv_format_MPV_FORMAT_NONE,
    }
}

/// `playlist_entry_id` in the answer of `loadfile`.
fn entry_of(result: &sys::mpv_node) -> Option<i64> {
    if result.format != sys::mpv_format_MPV_FORMAT_NODE_MAP {
        return None;
    }
    // SAFETY: a map filled by mpv: `num` keys and values, and each value has the type its format says.
    unsafe {
        let list = &*result.u.list;
        (0..list.num as usize).find_map(|i| {
            let value = &*list.values.add(i);
            let wanted = CStr::from_ptr(*list.keys.add(i)) == c"playlist_entry_id"
                && value.format == sys::mpv_format_MPV_FORMAT_INT64;
            if wanted { Some(value.u.int64) } else { None }
        })
    }
}
