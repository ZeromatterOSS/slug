//! GNU-only test diagnostic. No semantic owners or allocation pointers are retained.
//! The warmed C unwinder can have foreign allocator/latency costs; supervision still applies.
use std::cell::Cell;
use std::io::Write;
use std::io::{self};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

const LIMIT: usize = 8;
const FRAMES: usize = 48;
const RANGES: usize = 16;
const REQUEST: usize = 1 << 20;
const LATE: usize = 160 << 20;
thread_local! { static ENTERED: Cell<bool> = const { Cell::new(false) }; }

#[derive(Clone, Copy, Default)]
struct Range {
    start: usize,
    end: usize,
}
impl Range {
    fn at(bias: usize, address: usize, size: usize) -> Option<Self> {
        let start = bias.checked_add(address)?;
        let end = start.checked_add(size)?;
        (start < end).then_some(Self { start, end })
    }
}
#[derive(Clone, Copy)]
struct Image {
    bias: usize,
    ranges: [Range; RANGES],
    len: usize,
    valid: bool,
}
impl Image {
    const fn empty() -> Self {
        Self {
            bias: 0,
            ranges: [Range { start: 0, end: 0 }; RANGES],
            len: 0,
            valid: false,
        }
    }
    fn relative(&self, pc: usize) -> Option<usize> {
        self.ranges
            .get(..self.len)?
            .iter()
            .any(|r| r.start <= pc && pc < r.end)
            .then(|| pc.checked_sub(self.bias))
            .flatten()
    }
}
#[derive(Clone, Copy)]
struct Row {
    present: bool,
    kind: u8,
    old: usize,
    new: usize,
    align: usize,
    live: usize,
    pcs: [usize; FRAMES],
    len: usize,
    foreign: usize,
    truncated: bool,
}
impl Row {
    const fn empty() -> Self {
        Self {
            present: false,
            kind: 0,
            old: 0,
            new: 0,
            align: 0,
            live: 0,
            pcs: [0; FRAMES],
            len: 0,
            foreign: 0,
            truncated: false,
        }
    }
}
#[derive(Clone, Copy)]
struct Data {
    image: Image,
    rows: [Row; LIMIT],
}
struct Recorder {
    used: AtomicBool,
    enabled: AtomicBool,
    next: AtomicUsize,
    active: AtomicUsize,
    busy: AtomicUsize,
    tls: AtomicUsize,
    reentrant: AtomicUsize,
    invalid: AtomicUsize,
    omitted: AtomicUsize,
    data: Mutex<Data>,
}
impl Recorder {
    const fn new() -> Self {
        Self {
            used: AtomicBool::new(false),
            enabled: AtomicBool::new(false),
            next: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            busy: AtomicUsize::new(0),
            tls: AtomicUsize::new(0),
            reentrant: AtomicUsize::new(0),
            invalid: AtomicUsize::new(0),
            omitted: AtomicUsize::new(0),
            data: Mutex::new(Data {
                image: Image::empty(),
                rows: [Row::empty(); LIMIT],
            }),
        }
    }
    fn arm(&self, image: Image) -> bool {
        if !self.claim() {
            return false;
        }
        self.initialize(image)
    }
    fn claim(&self) -> bool {
        !self.used.swap(true, Ordering::AcqRel)
    }
    fn initialize(&self, image: Image) -> bool {
        if !image.valid {
            self.invalid.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let Ok(mut data) = self.data.try_lock() else {
            self.invalid.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        data.image = image;
        drop(data);
        self.enabled.store(true, Ordering::Release);
        true
    }
    fn disable(&self) {
        self.enabled.store(false, Ordering::SeqCst);
    }
    fn enter(&self) -> Option<Entry> {
        match ENTERED.try_with(|cell| cell.replace(true)) {
            Ok(false) => Some(Entry),
            Ok(true) => {
                self.reentrant.fetch_add(1, Ordering::Relaxed);
                None
            }
            Err(_) => {
                self.tls.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }
    fn begin(&self, size: usize, live: usize) -> Option<(Active<'_>, usize)> {
        self.active.fetch_add(1, Ordering::SeqCst);
        let active = Active(self);
        self.reserve(size, live).map(|slot| (active, slot))
    }
    fn image_for_capture(&self) -> Option<Image> {
        let image = match self.data.try_lock() {
            Ok(data) => data.image,
            Err(std::sync::TryLockError::WouldBlock) => {
                self.busy.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                self.invalid.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        self.enabled.load(Ordering::SeqCst).then_some(image)
    }
    fn reserve(&self, size: usize, live: usize) -> Option<usize> {
        if size < REQUEST || live < LATE || !self.enabled.load(Ordering::Acquire) {
            return None;
        }
        let n = self.next.load(Ordering::Relaxed);
        if n >= LIMIT {
            self.omitted.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        // One attempt, no CAS retry or blocking in the allocator.
        match self
            .next
            .compare_exchange(n, n + 1, Ordering::AcqRel, Ordering::Relaxed)
        {
            Ok(_) => Some(n),
            Err(_) => {
                self.busy.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }
    fn publish(&self, slot: usize, row: Row) {
        match self.data.try_lock() {
            Ok(mut data) => match data.rows.get_mut(slot) {
                Some(target) => *target = row,
                None => {
                    self.invalid.fetch_add(1, Ordering::Relaxed);
                }
            },
            Err(std::sync::TryLockError::WouldBlock) => {
                self.busy.fetch_add(1, Ordering::Relaxed);
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                self.invalid.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}
static RECORDER: Recorder = Recorder::new();
const _: () = assert!(std::mem::size_of::<Recorder>() <= 8192);

// Loader callback runs only during disabled setup. GNU supplies valid loader-owned
// pointers for the duration of this callback; size and alignment are checked before
// reading the prefix/table. Never dereference a captured PC or retain loader pointers.
unsafe extern "C" fn main_image(
    info: *mut libc::dl_phdr_info,
    size: usize,
    context: *mut libc::c_void,
) -> libc::c_int {
    let needed = std::mem::offset_of!(libc::dl_phdr_info, dlpi_phnum)
        + std::mem::size_of::<libc::Elf64_Half>();
    if info.is_null()
        || context.is_null()
        || size < needed
        || (info as usize) % std::mem::align_of::<libc::dl_phdr_info>() != 0
    {
        return 1;
    }
    // SAFETY: validated prefix and callback-owned pointers; x86_64 GNU ABI only.
    let (name, headers, count, bias) = unsafe {
        (
            (*info).dlpi_name,
            (*info).dlpi_phdr,
            (*info).dlpi_phnum as usize,
            (*info).dlpi_addr as usize,
        )
    };
    if name.is_null() {
        return 1;
    }
    // GNU identifies the main executable with an empty, valid C name.
    if unsafe { *name } != 0 {
        return 0;
    }
    if headers.is_null()
        || count == 0
        || count > 128
        || (headers as usize) % std::mem::align_of::<libc::Elf64_Phdr>() != 0
        || (headers as usize)
            .checked_add(count * std::mem::size_of::<libc::Elf64_Phdr>())
            .is_none()
    {
        return 1;
    }
    let mut image = Image::empty();
    image.bias = bias;
    for i in 0..count {
        // SAFETY: GNU's table has count entries, bounded above; aligned pointer.
        let header = unsafe { &*headers.add(i) };
        if header.p_type != libc::PT_LOAD || header.p_flags & libc::PF_X == 0 {
            continue;
        }
        let Some(checked) = Range::at(bias, header.p_vaddr as usize, header.p_memsz as usize)
        else {
            return 1;
        };
        let Some(range) = image.ranges.get_mut(image.len) else {
            return 1;
        };
        *range = checked;
        image.len += 1;
    }
    image.valid = image.len != 0;
    // SAFETY: setup passes its exclusive, aligned Image pointer and retains it.
    unsafe {
        *context.cast::<Image>() = image;
    }
    1
}
fn count(result: libc::c_int) -> Option<usize> {
    usize::try_from(result).ok().filter(|n| *n <= FRAMES)
}
fn setup() -> Image {
    let mut image = Image::empty();
    let mut scratch = [std::ptr::null_mut(); FRAMES];
    // SAFETY: initialized fixed arrays, exact capacity; no activation during loader
    // traversal or first unwinder use. GNU may load libgcc/allocate foreign storage.
    let warm = unsafe { libc::backtrace(scratch.as_mut_ptr(), FRAMES as libc::c_int) };
    if count(warm).is_none_or(|n| n == 0) {
        return image;
    }
    unsafe {
        libc::dl_iterate_phdr(Some(main_image), (&mut image as *mut Image).cast());
    }
    if !scratch
        .into_iter()
        .any(|pc| image.relative(pc as usize).is_some())
    {
        image.valid = false;
    }
    image
}
struct Entry;
impl Drop for Entry {
    fn drop(&mut self) {
        let _ = ENTERED.try_with(|cell| cell.set(false));
    }
}
struct Active<'a>(&'a Recorder);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

// GlobalAlloc entry: no Rust allocation, IO, formatting, blocking lock, loader
// traversal, assertions or unwinding path. C unwinder safety is GNU-specific and
// explicitly supervised; nested System accounting continues while sampling skips.
pub(super) fn record(kind: u8, old: usize, new: usize, align: usize, live: usize) {
    if new < REQUEST || live < LATE || !RECORDER.enabled.load(Ordering::Acquire) {
        return;
    }
    let Some(_entry) = RECORDER.enter() else {
        return;
    };
    let Some((_active, slot)) = RECORDER.begin(new, live) else {
        return;
    };
    // A stale entrant retires without calling C. An already admitted capture can
    // complete after disable; active remains nonzero until publication finishes.
    let Some(image) = RECORDER.image_for_capture() else {
        return;
    };
    let mut scratch = [std::ptr::null_mut(); FRAMES];
    // SAFETY: initialized stack buffer of the exact passed length; no lock held.
    let result = unsafe { libc::backtrace(scratch.as_mut_ptr(), FRAMES as libc::c_int) };
    let Some(n) = count(result) else {
        RECORDER.invalid.fetch_add(1, Ordering::Relaxed);
        return;
    };
    let mut row = Row {
        present: true,
        kind,
        old,
        new,
        align,
        live,
        truncated: n == FRAMES,
        ..Row::empty()
    };
    let Some(raw) = scratch.get(..n) else {
        RECORDER.invalid.fetch_add(1, Ordering::Relaxed);
        return;
    };
    for pc in raw {
        if let Some(offset) = image.relative(*pc as usize) {
            let Some(target) = row.pcs.get_mut(row.len) else {
                RECORDER.invalid.fetch_add(1, Ordering::Relaxed);
                return;
            };
            *target = offset;
            row.len += 1;
        } else {
            row.foreign += 1;
        }
    }
    RECORDER.publish(slot, row);
}

pub(super) struct Guard;
impl Guard {
    pub(super) fn start() -> Self {
        // Outside allocator: setup/one-shot failure is a diagnostic prerequisite.
        assert!(RECORDER.claim(), "callsite diagnostic is one-shot");
        assert!(RECORDER.initialize(setup()), "bounded GNU callsite setup");
        Self
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        disable();
    }
}
pub(super) fn disable() {
    RECORDER.disable();
}
pub(super) struct Teardown;
impl Drop for Teardown {
    fn drop(&mut self) {
        disable();
    }
}
pub(super) fn teardown_guard() -> Option<Teardown> {
    RECORDER.enabled.load(Ordering::Acquire).then_some(Teardown)
}

fn write(
    recorder: &Recorder,
    output: &mut impl Write,
    cursor: &mut u8,
    sample: usize,
) -> io::Result<()> {
    // Sample active BEFORE copying rows. On final disabled drain, a capture that
    // passed the last enabled check either published before this copy or leaves
    // incomplete set conservatively. SeqCst ties that check/add to disable/drain.
    let inflight = recorder.active.load(Ordering::SeqCst);
    // IO runs after the fixed copy releases the lock. No waits for active capture.
    let data = match recorder.data.try_lock() {
        Ok(data) => *data,
        Err(_) => {
            recorder.busy.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
    };
    let mut published = 0;
    for (attempt, row) in data.rows.iter().enumerate() {
        if !row.present {
            continue;
        }
        published += 1;
        let bit = 1u8 << attempt;
        if *cursor & bit != 0 {
            continue;
        }
        writeln!(
            output,
            "WP1202_CALLSITE attempt={attempt} kind={} old_bytes={} new_bytes={} align={} rust_live_bytes={} frames={} foreign={} truncated={}",
            row.kind,
            row.old,
            row.new,
            row.align,
            row.live,
            row.len,
            row.foreign,
            u8::from(row.truncated)
        )?;
        for (frame, pc) in row.pcs.iter().take(row.len).enumerate() {
            writeln!(
                output,
                "WP1202_FRAME attempt={attempt} frame={frame} relative_pc={pc}"
            )?;
        }
        *cursor |= bit;
    }
    writeln!(
        output,
        "WP1202_STATE sample={sample} initialized={} enabled={} reserved={} published={published} inflight={inflight} busy={} tls={} reentrant={} invalid={} omitted={} incomplete={}",
        u8::from(data.image.valid),
        u8::from(recorder.enabled.load(Ordering::Acquire)),
        recorder.next.load(Ordering::Acquire),
        recorder.busy.load(Ordering::Relaxed),
        recorder.tls.load(Ordering::Relaxed),
        recorder.reentrant.load(Ordering::Relaxed),
        recorder.invalid.load(Ordering::Relaxed),
        recorder.omitted.load(Ordering::Relaxed),
        u8::from(inflight != 0)
    )
}
pub(super) fn drain(output: &mut impl Write, cursor: &mut u8, sample: usize) -> io::Result<()> {
    write(&RECORDER, output, cursor, sample)
}

pub(super) fn verify() {
    let local = Recorder::new();
    let image = Image {
        bias: 100,
        ranges: [Range {
            start: 110,
            end: 120,
        }; RANGES],
        len: 1,
        valid: true,
    };
    assert_eq!(local.reserve(REQUEST, LATE), None);
    assert!(local.arm(image));
    assert!(!local.arm(image));
    assert!(local.enabled.load(Ordering::Acquire));
    assert_eq!(local.reserve(REQUEST - 1, LATE), None);
    assert_eq!(local.reserve(REQUEST, LATE - 1), None);
    assert_eq!(image.relative(109), None);
    assert_eq!(image.relative(110), Some(10));
    assert_eq!(image.relative(120), None);
    assert_eq!(Image { bias: 121, ..image }.relative(110), None);
    assert_eq!(count(-1), None);
    assert_eq!(count(49), None);
    assert_eq!(count(48), Some(48));
    assert!(Range::at(usize::MAX, 1, 1).is_none());
    assert!(Range::at(0, usize::MAX, 1).is_none());
    assert!(Range::at(0, 0, 0).is_none());
    for slot in 0..LIMIT {
        assert_eq!(local.reserve(REQUEST, LATE), Some(slot));
    }
    assert_eq!(local.reserve(REQUEST, LATE), None);
    let lock = local.data.lock().unwrap();
    local.publish(0, Row::empty());
    assert_eq!(local.busy.load(Ordering::Relaxed), 1);
    drop(lock);
    for kind in 0..3 {
        local.publish(
            kind as usize,
            Row {
                present: true,
                kind,
                old: if kind == 2 { 42 } else { 0 },
                new: REQUEST,
                align: 8,
                live: LATE,
                pcs: [usize::MAX; FRAMES],
                len: FRAMES,
                foreign: 0,
                truncated: true,
            },
        );
    }
    local.active.store(1, Ordering::Release);
    local.disable();
    assert_eq!(local.reserve(REQUEST, LATE), None);
    assert!(!local.arm(image));
    let mut output = Vec::new();
    let mut cursor = 0;
    for counter in [
        &local.busy,
        &local.tls,
        &local.reentrant,
        &local.invalid,
        &local.omitted,
    ] {
        counter.store(usize::MAX, Ordering::Relaxed);
    }
    write(&local, &mut output, &mut cursor, 256).unwrap();
    let text = std::str::from_utf8(&output).unwrap();
    assert!(text.contains("old_bytes=42 "));
    assert!(text.contains("incomplete=1"));
    assert!(text.lines().all(|line| line.len() + 1 <= 512));
    local.active.store(0, Ordering::Release);
    output.clear();
    write(&local, &mut output, &mut cursor, 256).unwrap();
    let text = std::str::from_utf8(&output).unwrap();
    assert!(!text.contains("WP1202_CALLSITE "));
    assert!(text.contains("incomplete=0"));
    local.reentrant.store(0, Ordering::Relaxed);
    let entry = local.enter().unwrap();
    assert!(local.enter().is_none());
    assert_eq!(local.reentrant.load(Ordering::Relaxed), 1);
    drop(entry);
    assert!(local.enter().is_some());
    let stale = Recorder::new();
    assert!(stale.arm(image));
    let (active, _) = stale.begin(REQUEST, LATE).unwrap();
    stale.disable();
    assert!(stale.image_for_capture().is_none());
    assert_eq!(stale.active.load(Ordering::Acquire), 1);
    drop(active);
    assert_eq!(stale.active.load(Ordering::Acquire), 0);
    assert!(stale.begin(REQUEST, LATE).is_none());
    let poisoned = Recorder::new();
    let _ = std::panic::catch_unwind(|| {
        let _lock = poisoned.data.lock().unwrap();
        panic!("synthetic recorder poison");
    });
    assert!(poisoned.image_for_capture().is_none());
    assert_eq!(poisoned.invalid.load(Ordering::Relaxed), 1);
    assert!(std::mem::size_of::<Recorder>() <= 8192);
    // Outside-hook GNU shape check; never arm/reset the process recorder.
    assert!(setup().valid);
}
