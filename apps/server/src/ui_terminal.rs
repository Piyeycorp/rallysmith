//! Terminal colors and scoped interactive Windows UI screen/input.
use std::io::{self, IsTerminal, Write};

fn color_requested(terminal: bool, no_color: bool, term: Option<&str>) -> bool {
    terminal && !no_color && term != Some("dumb")
}

pub(super) fn terminal_colors(supported: bool) -> bool {
    color_requested(
        supported,
        std::env::var_os("NO_COLOR").is_some(),
        std::env::var("TERM").ok().as_deref(),
    )
}

pub(super) fn paint(text: &str, code: &str, colors: bool) -> String {
    if colors {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}

#[derive(Default)]
pub(super) struct UiTerminal {
    virtual_terminal: bool,
    alternate: bool,
    #[cfg(windows)]
    output: Option<(std::os::windows::io::RawHandle, u32)>,
    #[cfg(windows)]
    input: Option<(std::os::windows::io::RawHandle, u32)>,
    #[cfg(windows)]
    signal_handler: bool,
}

impl UiTerminal {
    pub(super) fn for_output() -> Self {
        let mut terminal = Self::default();
        if io::stdout().is_terminal() && std::env::var("TERM").ok().as_deref() != Some("dumb") {
            #[cfg(windows)]
            terminal.configure_output();
            #[cfg(not(windows))]
            {
                terminal.virtual_terminal = true;
            }
        }
        terminal
    }

    pub(super) fn new() -> io::Result<Self> {
        let mut terminal = Self::for_output();
        #[cfg(windows)]
        terminal.configure_input()?;
        if terminal.interactive() {
            // Mark this before writing so a partial write also takes the cleanup path.
            terminal.alternate = true;
            let mut output = io::stdout().lock();
            output.write_all(b"\x1b[?1049h\x1b[2J\x1b[H")?;
            output.flush()?;
        }
        Ok(terminal)
    }

    pub(super) fn supports_colors(&self) -> bool {
        self.virtual_terminal
    }

    pub(super) fn interactive(&self) -> bool {
        #[cfg(windows)]
        {
            self.input.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub(super) fn quit_requested(&self) -> io::Result<bool> {
        #[cfg(windows)]
        {
            self.poll_key()
        }
        #[cfg(not(windows))]
        {
            Ok(false)
        }
    }
}

impl Drop for UiTerminal {
    fn drop(&mut self) {
        if self.alternate {
            let mut output = io::stdout().lock();
            let _ = output.write_all(b"\x1b[0m\x1b[?1049l");
            let _ = output.flush();
        }
        #[cfg(windows)]
        self.restore_modes();
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::sync::atomic::{AtomicBool, Ordering};

    static INTERRUPTED: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn interrupt(kind: u32) -> i32 {
        if matches!(kind, 0 | 1) {
            // The callback runs on a Windows thread. The UI loop does all I/O/cleanup.
            INTERRUPTED.store(true, Ordering::Relaxed);
            1
        } else {
            0
        }
    }

    #[derive(Clone, Copy, Default)]
    #[repr(C)]
    struct KeyEvent {
        down: i32,
        repeat: u16,
        virtual_key: u16,
        scan: u16,
        character: u16,
        modifiers: u32,
    }

    #[derive(Clone, Copy)]
    #[repr(C)]
    union Event {
        key: KeyEvent,
        padding: [u32; 4],
    }

    #[derive(Clone, Copy)]
    #[repr(C)]
    struct InputRecord {
        kind: u16,
        event: Event,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
        fn GetNumberOfConsoleInputEvents(handle: *mut c_void, count: *mut u32) -> i32;
        fn ReadConsoleInputW(
            handle: *mut c_void,
            records: *mut InputRecord,
            length: u32,
            read: *mut u32,
        ) -> i32;
    }

    fn is_quit(key: KeyEvent) -> bool {
        key.down != 0 && matches!(key.character, 81 | 113) && key.modifiers & 0x0f == 0
    }

    impl UiTerminal {
        pub(super) fn configure_output(&mut self) {
            let output = io::stdout().as_raw_handle();
            let mut mode = 0;
            // Retain the exact original modes, including when the caller already enabled VT.
            if unsafe {
                GetConsoleMode(output, &mut mode) != 0 && SetConsoleMode(output, mode | 4) != 0
            } {
                self.output = Some((output, mode));
                self.virtual_terminal = true;
            }
        }

        pub(super) fn configure_input(&mut self) -> io::Result<()> {
            if !self.virtual_terminal || !io::stdin().is_terminal() {
                return Ok(());
            }
            let input = io::stdin().as_raw_handle();
            let mut mode = 0;
            if unsafe {
                GetConsoleMode(input, &mut mode) != 0 && SetConsoleMode(input, mode & !6) != 0
            } {
                // Disable line input and echo; low-level key events need no Enter.
                self.input = Some((input, mode));
                INTERRUPTED.store(false, Ordering::Relaxed);
                if unsafe { SetConsoleCtrlHandler(Some(interrupt), 1) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                self.signal_handler = true;
            }
            Ok(())
        }

        pub(super) fn poll_key(&self) -> io::Result<bool> {
            if INTERRUPTED.load(Ordering::Relaxed) {
                return Ok(true);
            }
            let Some((input, _)) = self.input else {
                return Ok(false);
            };
            let mut count = 0;
            if unsafe { GetNumberOfConsoleInputEvents(input, &mut count) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if count == 0 {
                return Ok(false);
            }
            let mut records = [InputRecord {
                kind: 0,
                event: Event { padding: [0; 4] },
            }; 32];
            let mut read = 0;
            if unsafe { ReadConsoleInputW(input, records.as_mut_ptr(), count.min(32), &mut read) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
            // Only KEY_EVENT carries KeyEvent data. Ignore key-up, modifiers and other events.
            Ok(records[..read as usize]
                .iter()
                .any(|record| record.kind == 1 && is_quit(unsafe { record.event.key })))
        }

        pub(super) fn restore_modes(&mut self) {
            for (handle, mode) in [self.input.take(), self.output.take()]
                .into_iter()
                .flatten()
            {
                unsafe { SetConsoleMode(handle, mode) };
            }
            if self.signal_handler {
                unsafe { SetConsoleCtrlHandler(Some(interrupt), 0) };
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn quit_requires_unmodified_q_key_down_and_matches_windows_layout() {
            assert_eq!(std::mem::size_of::<KeyEvent>(), 16);
            assert_eq!(std::mem::size_of::<InputRecord>(), 20);
            let key = KeyEvent {
                down: 1,
                character: 113,
                ..KeyEvent::default()
            };
            assert!(is_quit(key));
            assert!(is_quit(KeyEvent {
                character: 81,
                modifiers: 0x10,
                ..key
            }));
            assert!(!is_quit(KeyEvent { down: 0, ..key }));
            assert!(!is_quit(KeyEvent {
                character: 120,
                ..key
            }));
            for modifiers in [1, 2, 4, 8] {
                assert!(!is_quit(KeyEvent { modifiers, ..key }));
            }
        }
    }
}

#[cfg(test)]
mod color_tests {
    use super::*;

    #[test]
    fn colors_require_a_terminal_and_respect_no_color_and_dumb_terminals() {
        assert!(color_requested(true, false, None));
        assert!(color_requested(true, false, Some("xterm-256color")));
        assert!(!color_requested(false, false, None));
        assert!(!color_requested(true, true, None));
        assert!(!color_requested(true, false, Some("dumb")));
    }
}
