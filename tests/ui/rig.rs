//! The rig: a headless labwc of the test's own, a backdrop of known pixels,
//! virtual input, the real binary running inside it, and the tools that read
//! the screen and the clipboard back.
//!
//!   test --keys, clicks--> Input --virtual devices--> labwc --> bnkscreenshot
//!     ^                                                 |             |
//!     +----- screenshot (grim), paste (wl-paste) <------+             |
//!     +----- probe lines (stdout) <-----------------------------------+
//!
//! Everything a run touches lives under one temp directory: the compositor's
//! socket and configuration, the app's home with its pictures directory, every
//! screenshot, and the logs. Nothing reaches the session the tests are started
//! from, and two tests never share a compositor.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::backdrop::Backdrop;
use crate::input::Input;
use crate::probe::Probe;

/// The headless output wlroots creates, in device pixels.
pub const OUTPUT: (u32, u32) = (1280, 720);

/// How long anything is given to happen before the test fails. Generous: a
/// loaded machine should fail a test for being wrong, not for being slow.
const DEADLINE: Duration = Duration::from_secs(15);

/// How often a wait on a process looks again.
const POLL: Duration = Duration::from_millis(20);

/// How many of an app's last stdout lines a failure shows.
const RECENT_LINES: usize = 30;

/// The longest path a Unix socket address holds, without its NUL.
const SOCKET_PATH_MAX: usize = 107;

/// The longest name of a socket the app creates in the runtime directory.
const LONGEST_SOCKET_NAME: &str = "bnkscreenshot.sock";

/// labwc loads its default bindings when the configuration has none, so each
/// section holds one binding that does nothing. That leaves no compositor
/// binding to take a key or a click the app should get.
const RC_XML: &str = r#"<?xml version="1.0"?>
<labwc_config>
  <keyboard>
    <keybind key="W-F24"><action name="None"/></keybind>
  </keyboard>
  <mouse>
    <context name="Root">
      <mousebind button="Left" action="Press"><action name="None"/></mousebind>
    </context>
  </mouse>
</labwc_config>
"#;

const USER_DIRS: &str = "XDG_PICTURES_DIR=\"$HOME/pics\"\n";

pub struct Rig {
    dir: PathBuf,
    compositor: Compositor,
    pub input: Input,
    pub backdrop: Backdrop,
    /// How many apps and screenshots so far, to name their files.
    apps: usize,
    shots: usize,
}

impl Rig {
    /// Start a compositor with one output, covered by the backdrop pattern.
    /// name names the rig's directory; keep it short, since the sockets in it
    /// have a length limit.
    pub fn start(name: &str) -> Rig {
        Rig::launch(name, None)
    }

    /// Start a compositor with outputs side by side, each covered by the
    /// backdrop pattern.
    pub fn with_outputs(name: &str, outputs: u32) -> Rig {
        Rig::launch(name, Some(outputs))
    }

    fn launch(name: &str, outputs: Option<u32>) -> Rig {
        let dir = rig_dir(name);
        let longest = dir.join("runtime").join(LONGEST_SOCKET_NAME);
        assert!(
            longest.as_os_str().len() <= SOCKET_PATH_MAX,
            "the rig name {name:?} makes {} too long for a socket",
            longest.display()
        );
        for sub in ["runtime", "config/labwc", "home/.config", "home/pics"] {
            fs::create_dir_all(dir.join(sub)).expect("create the rig directory");
        }
        // The runtime directory holds the compositor's socket, and a
        // compositor refuses one that others can read.
        fs::set_permissions(dir.join("runtime"), fs::Permissions::from_mode(0o700))
            .expect("restrict the runtime directory");
        fs::write(dir.join("config/labwc/rc.xml"), RC_XML).expect("write rc.xml");
        fs::write(dir.join("home/.config/user-dirs.dirs"), USER_DIRS)
            .expect("write user-dirs.dirs");

        // Compositor output goes to a file, not a pipe: nothing reads it until
        // a test fails.
        let log = File::create(dir.join("labwc.log")).expect("open the compositor log");
        let mut command = session_command("labwc", &dir);
        command
            .arg("-C")
            .arg(dir.join("config/labwc"))
            .env("WLR_BACKENDS", "headless")
            .env("WLR_RENDERER", "pixman")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            // labwc is the display here, so it must not find one to nest in.
            .env_remove("WAYLAND_DISPLAY")
            .stdout(Stdio::null())
            .stderr(Stdio::from(log));
        if let Some(outputs) = outputs {
            command.env("WLR_HEADLESS_OUTPUTS", outputs.to_string());
        }
        let mut compositor = Compositor(command.spawn().expect("start labwc (is it installed?)"));

        let socket = dir.join("runtime/wayland-0");
        let deadline = Instant::now() + DEADLINE;
        while !socket.exists() {
            let exited = compositor.0.try_wait().expect("check on labwc");
            assert!(
                exited.is_none() && Instant::now() < deadline,
                "labwc never opened its socket ({exited:?}); see {}",
                dir.join("labwc.log").display()
            );
            std::thread::sleep(POLL);
        }
        let input = Input::connect(&socket);
        let backdrop = Backdrop::start(&socket);
        Rig {
            dir,
            compositor,
            input,
            backdrop,
            apps: 0,
            shots: 0,
        }
    }

    /// Start bnkscreenshot in the rig with probe lines on. Each call starts
    /// another instance.
    pub fn app(&mut self) -> App {
        self.apps += 1;
        let label = format!("app-{}", self.apps);
        let stderr_path = self.dir.join(format!("{label}.log"));
        let stderr = File::create(&stderr_path).expect("open the app log");
        let mut child = session_command(env!("CARGO_BIN_EXE_bnkscreenshot"), &self.dir)
            .env("BNKSCREENSHOT_PROBE", "1")
            .env("LC_ALL", "C.UTF-8")
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr))
            .spawn()
            .expect("start bnkscreenshot");
        let stdout = child.stdout.take().expect("the app's stdout");
        App {
            child,
            lines: read_lines(stdout),
            log: Vec::new(),
            probes: Vec::new(),
            from: 0,
            stderr_path,
            label,
            dir: self.dir.clone(),
        }
    }

    /// Start bnkscreenshot and wait until its overlay shows on every output.
    /// The app prints a frame line once the commit is on its way to the
    /// compositor, so input sent after this lands on the overlay.
    pub fn overlay(&mut self) -> App {
        let names: Vec<String> = self.input.outputs().into_iter().map(|o| o.name).collect();
        let mut app = self.app();
        let mut shown: Vec<String> = Vec::new();
        while shown.len() < names.len() {
            let probe = app.wait("the overlay on every output", |p| {
                p.frame().is_some() && p.output().is_some_and(|o| !shown.iter().any(|s| s == o))
            });
            shown.push(probe.output().unwrap_or_default().to_string());
        }
        app
    }

    /// Capture every output with grim and decode the picture. The file stays
    /// in the rig's directory, numbered in order and named after tag.
    pub fn screenshot(&mut self, tag: &str) -> Image {
        self.shots += 1;
        let path = self.dir.join(format!("{:02}-{tag}.png", self.shots));
        let mut grim = session_command("grim", &self.dir);
        grim.arg(&path);
        self.run("grim", grim, &[]);
        Image::decode(&fs::read(&path).expect("read the screenshot"))
    }

    /// Take screenshots until one satisfies done, and return it. Each is kept
    /// in the rig's directory, named after tag.
    pub fn wait_for_screen(&mut self, tag: &str, done: impl Fn(&Image) -> bool) -> Image {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let shot = self.screenshot(tag);
            if done(&shot) {
                return shot;
            }
            if Instant::now() >= deadline {
                self.fail(&format!("timed out waiting for the screen to show {tag}"));
            }
            std::thread::sleep(POLL * 10);
        }
    }

    /// What the clipboard holds as mime, read with wl-paste.
    pub fn paste(&self, mime: &str) -> Vec<u8> {
        let mut paste = session_command("wl-paste", &self.dir);
        paste.args(["--no-newline", "--type", mime]);
        self.run("wl-paste", paste, &[])
    }

    /// The types the clipboard offers, in the order offered, read with
    /// wl-paste --list-types.
    pub fn clipboard_types(&self) -> Vec<String> {
        let mut list = session_command("wl-paste", &self.dir);
        list.arg("--list-types");
        String::from_utf8_lossy(&self.run("wl-paste", list, &[]))
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// Put text on the clipboard with wl-copy, as another app would. wl-copy
    /// keeps serving it from the background until the selection changes or
    /// the compositor exits; the command returns once the selection is set.
    pub fn copy_text(&self, text: &str) {
        // The background server inherits stdout and stderr, so neither is a
        // pipe that would stay open after the command returns.
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("wl-copy.log"))
            .expect("open the wl-copy log");
        let mut child = session_command("wl-copy", &self.dir)
            .args(["--type", "text/plain"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            .spawn()
            .expect("start wl-copy (is wl-clipboard installed?)");
        let mut stdin = child.stdin.take().expect("wl-copy's stdin");
        stdin
            .write_all(text.as_bytes())
            .expect("give wl-copy the text");
        drop(stdin);
        let status = wait_for(&mut child).unwrap_or_else(|| self.fail("wl-copy did not finish"));
        if !status.success() {
            self.fail(&format!("wl-copy failed: {status}"));
        }
    }

    /// Set the scale of every output and repaint the backdrop to match.
    pub fn set_output_scale(&mut self, scale: f64) {
        self.input.set_output_scale(scale);
        self.backdrop.fit(&self.input.outputs());
    }

    /// Swap the app's user-dirs.dirs for a FIFO. Opening a FIFO to read
    /// waits for a writer, so the app's read of it hangs the way a read from
    /// storage that stopped answering does, until release_user_dirs.
    pub fn stall_user_dirs(&self) {
        let path = self.dir.join("home/.config/user-dirs.dirs");
        fs::remove_file(&path).expect("remove user-dirs.dirs");
        let mut mkfifo = Command::new("mkfifo");
        mkfifo.arg(&path);
        self.run("mkfifo", mkfifo, &[]);
    }

    /// Write the usual user-dirs.dirs text into the stalled FIFO. The open
    /// waits for the app's reader, so it runs on a thread of its own; a test
    /// whose app never reads fails on its own deadline.
    pub fn release_user_dirs(&self) {
        let path = self.dir.join("home/.config/user-dirs.dirs");
        std::thread::spawn(move || {
            if let Ok(mut fifo) = OpenOptions::new().write(true).open(&path) {
                let _ = fifo.write_all(USER_DIRS.as_bytes());
            }
        });
    }

    /// The pictures directory the app saves into.
    pub fn pics(&self) -> PathBuf {
        self.dir.join("home/pics")
    }

    /// Every file under the pictures directory, sorted.
    pub fn pics_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut dirs = vec![self.pics()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(&dir).expect("list the pictures directory") {
                let path = entry.expect("a pictures entry").path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        files.sort();
        files
    }

    /// Run a tool to completion within the deadline, with input on its stdin,
    /// and return its stdout. A failure or a hang fails the test with what
    /// the tool printed on stderr.
    fn run(&self, what: &str, mut command: Command, input: &[u8]) -> Vec<u8> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| self.fail(&format!("start {what} (is it installed?): {e}")));
        let mut stdin = child.stdin.take().expect("the tool's stdin");
        stdin.write_all(input).expect("give the tool its input");
        drop(stdin);
        // Read both pipes while the tool runs, so a full pipe never stops it.
        let stdout = read_all(child.stdout.take().expect("the tool's stdout"));
        let stderr = read_all(child.stderr.take().expect("the tool's stderr"));
        let status =
            wait_for(&mut child).unwrap_or_else(|| self.fail(&format!("{what} did not finish")));
        let stdout = stdout.recv().unwrap_or_default();
        let stderr = stderr.recv().unwrap_or_default();
        if !status.success() {
            self.fail(&format!(
                "{what} failed ({status}): {}",
                String::from_utf8_lossy(&stderr)
            ));
        }
        stdout
    }

    fn fail(&self, why: &str) -> ! {
        panic!(
            "{why}\ncompositor log: {}\nrig kept at {}",
            self.dir.join("labwc.log").display(),
            self.dir.display()
        );
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // The app's surfaces, wl-copy's background server and the rig's own
        // clients all end with the compositor.
        self.compositor.stop();
        if std::thread::panicking() {
            eprintln!("the ui rig's files are in {}", self.dir.display());
        }
    }
}

/// A new, empty folder for one rig under the build folder. Nothing deletes
/// it: its screenshots and logs explain a failure, and cargo clean removes
/// it. The folder is created only if no earlier run left one by that name, so
/// a rig never starts beside another run's socket or pictures.
fn rig_dir(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let pid = std::process::id();
    for n in 0.. {
        let dir = root.join(format!("ui-{name}-{pid}-{n}"));
        match fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => panic!("cannot create {}: {e}", dir.display()),
        }
    }
    panic!("no free rig folder name for {name}");
}

/// The labwc process. Dropping it stops it, so a rig that fails while it
/// starts leaves nothing running.
struct Compositor(Child);

impl Compositor {
    fn stop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A command for program inside the rig's session: the rig's runtime
/// directory and display, and a home of its own, so nothing reaches the
/// session the tests run in.
fn session_command(program: &str, dir: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env("XDG_RUNTIME_DIR", dir.join("runtime"))
        .env("WAYLAND_DISPLAY", "wayland-0")
        .env("HOME", dir.join("home"))
        .env("XDG_CONFIG_HOME", dir.join("home/.config"))
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_PICTURES_DIR")
        .stdin(Stdio::null());
    command
}

/// Wait up to the deadline for child to exit. A child still running then is
/// killed, and the answer is None.
fn wait_for(child: &mut Child) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Some(status) = child.try_wait().expect("wait for a child process") {
            return Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(POLL);
    }
}

/// Read pipe to its end on a thread; the bytes arrive on the channel.
fn read_all(mut pipe: impl Read + Send + 'static) -> Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = tx.send(bytes);
    });
    rx
}

/// Read stdout line by line on a thread; the lines arrive on the channel,
/// which disconnects when the process closes its stdout.
fn read_lines(stdout: ChildStdout) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

/// One running bnkscreenshot, and every line it has printed.
pub struct App {
    child: Child,
    label: String,
    lines: Receiver<String>,
    /// Every stdout line so far, and the probe lines among them.
    log: Vec<String>,
    probes: Vec<Probe>,
    /// The probe line the last wait returned. The next wait looks from there.
    from: usize,
    stderr_path: PathBuf,
    dir: PathBuf,
}

impl App {
    /// Wait for a probe line that satisfies done, and return it.
    ///
    /// The search starts at the line the previous wait returned and goes
    /// forward through every line since, then through new lines as they
    /// arrive. So a state the app is already in counts, and an event line
    /// (done, served) is found even when later lines followed it. A wait
    /// for a state the app was in before the test's last action needs a
    /// condition that rules the old lines out, such as a frame number.
    pub fn wait(&mut self, what: &str, done: impl Fn(&Probe) -> bool) -> Probe {
        let deadline = Instant::now() + DEADLINE;
        let mut next = self.from;
        loop {
            while let Some(probe) = self.probes.get(next) {
                if done(probe) {
                    self.from = next;
                    return probe.clone();
                }
                next += 1;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(line) => self.record(line),
                Err(RecvTimeoutError::Timeout) => {
                    self.fail(&format!("timed out waiting for {what}"))
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.fail(&format!("the app exited while waiting for {what}"))
                }
            }
        }
    }

    /// Wait for the app to exit by itself and return its exit code.
    pub fn wait_exit(&mut self) -> i32 {
        match wait_for(&mut self.child) {
            Some(status) => status
                .code()
                .unwrap_or_else(|| self.fail(&format!("the app was killed: {status}"))),
            None => self.fail("the app did not exit"),
        }
    }

    /// Whether the app is still running.
    pub fn running(&mut self) -> bool {
        self.child.try_wait().expect("check on the app").is_none()
    }

    /// What the app has written to stderr.
    pub fn stderr(&self) -> String {
        fs::read_to_string(&self.stderr_path).unwrap_or_default()
    }

    fn record(&mut self, line: String) {
        if let Some(probe) = Probe::parse(&line) {
            self.probes.push(probe);
        }
        self.log.push(line);
    }

    fn fail(&mut self, why: &str) -> ! {
        // Whatever the app printed up to now belongs in the report.
        while let Ok(line) = self.lines.try_recv() {
            self.record(line);
        }
        let recent = &self.log[self.log.len().saturating_sub(RECENT_LINES)..];
        panic!(
            "{} ({}): {why}\nlast stdout lines:\n{}\nstderr:\n{}\nrig kept at {}",
            self.label,
            self.child.id(),
            recent.join("\n"),
            self.stderr(),
            self.dir.display()
        );
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A picture read back from a PNG: a screenshot or a pasted image, as 8-bit
/// RGB.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pixels: Vec<[u8; 3]>,
}

impl Image {
    /// Decode a PNG of 8 bits per channel, with or without alpha. Alpha is
    /// dropped.
    pub fn decode(png: &[u8]) -> Image {
        let options = zune_core::options::DecoderOptions::default().png_set_strip_to_8bit(true);
        let mut decoder =
            zune_png::PngDecoder::new_with_options(std::io::Cursor::new(png), options);
        let samples = match decoder.decode().expect("decode the PNG") {
            zune_core::result::DecodingResult::U8(samples) => samples,
            _ => panic!("the PNG is not 8 bits a channel"),
        };
        let (width, height) = decoder.dimensions().expect("the PNG's size");
        let channels = samples.len() / (width * height);
        assert!(channels >= 3, "the PNG is not in color");
        let pixels = (samples.chunks_exact(channels))
            .map(|p| [p[0], p[1], p[2]])
            .collect();
        Image {
            width: width as u32,
            height: height as u32,
            pixels,
        }
    }

    /// The color at x, y as 0xRRGGBB.
    pub fn get(&self, x: u32, y: u32) -> u32 {
        assert!(
            x < self.width && y < self.height,
            "{x},{y} is outside the {}x{} image",
            self.width,
            self.height
        );
        let [r, g, b] = self.pixels[(y * self.width + x) as usize];
        u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
    }

    /// The first pixel, in row order, whose color differs from expected(x, y)
    /// by more than tolerance in any channel, described for an assertion
    /// message; None when every pixel is within it.
    pub fn first_difference(
        &self,
        tolerance: u8,
        expected: impl Fn(u32, u32) -> u32,
    ) -> Option<String> {
        (0..self.height)
            .flat_map(|y| (0..self.width).map(move |x| (x, y)))
            .find_map(|(x, y)| {
                let (got, want) = (self.get(x, y), expected(x, y));
                (!near(got, want, tolerance))
                    .then(|| format!("at {x},{y}: got #{got:06x}, want #{want:06x}"))
            })
    }
}

/// Whether two 0xRRGGBB colors differ by at most tolerance in every channel.
pub fn near(a: u32, b: u32, tolerance: u8) -> bool {
    [16, 8, 0].iter().all(|shift| {
        let (a, b) = ((a >> shift) as u8, (b >> shift) as u8);
        a.abs_diff(b) <= tolerance
    })
}
