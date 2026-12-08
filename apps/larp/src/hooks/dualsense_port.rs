//! PS5 DualSense motor rumble split curve, R2 vehicle throttle notch, and
//! `PadHaptics` submix actuator streaming (ported from ReVIctory).

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};

use larp_game::hooks::DualSense;
use larp_loader::{call_site, detour};

fn env_disabled(name: &str) -> bool {
    std::env::var(name).as_deref() == Ok("0")
}

fn env_enabled(name: &str) -> bool {
    std::env::var(name).as_deref() == Ok("1")
}

// ============================================================================
// 1. PS5 single-strength rumble motor split curve
// ============================================================================

static RUMBLE_DUAL_EMITTER: AtomicUsize = AtomicUsize::new(0);
static RUMBLE_DUAL_TABLE: AtomicUsize = AtomicUsize::new(0);

type DualEmitterFn = unsafe extern "system" fn(*mut u8, usize, usize);

/// PS5 motor split curve (`sub_8B31570`): `(large motor, small motor)` for `x` in `0.0..=1.0`.
pub(crate) fn ps5_rumble_split(x: f32) -> (f32, f32) {
    let v = if x.is_nan() || x < 0.0 {
        0.0
    } else {
        x.min(1.0)
    };
    if v == 0.0 {
        (0.0, 0.0)
    } else if v < 0.1 {
        (0.0, v * 5.833_333_5 + 0.416_666_7)
    } else if v < 0.9 {
        (v * 0.925 + 0.075, 0.0)
    } else {
        (v * 0.925 + 0.075, 1.0)
    }
}

unsafe extern "system" fn ps5_single_rumble(this: *const u8, arg: usize, sink: usize) {
    if sink == 0 || this.is_null() {
        return;
    }
    let dual_emitter = RUMBLE_DUAL_EMITTER.load(Ordering::Acquire);
    let dual_table = RUMBLE_DUAL_TABLE.load(Ordering::Acquire);
    if dual_emitter == 0 || dual_table == 0 {
        return;
    }
    // SAFETY: `this` is the title's single-strength emitter object (strength at +0x10,
    // id at +8); `dual` matches the two-motor emitter object expected by `dual_emitter`.
    unsafe {
        let strength = std::ptr::read_unaligned(this.add(0x10).cast::<f32>());
        let (large, small) = ps5_rumble_split(strength);
        let mut dual = [0u8; 0x18];
        dual[..8].copy_from_slice(&dual_table.to_le_bytes());
        dual[8..12].copy_from_slice(&std::ptr::read_unaligned(this.add(8).cast::<[u8; 4]>()));
        dual[0x10..0x14].copy_from_slice(&small.to_le_bytes());
        dual[0x14..0x18].copy_from_slice(&large.to_le_bytes());
        let emit: DualEmitterFn = std::mem::transmute(dual_emitter);
        emit(dual.as_mut_ptr(), arg, sink);
    }
}

#[cfg(windows)]
unsafe fn install_ps5_rumble(base: usize, ds: &DualSense) -> bool {
    use windows_sys::Win32::System::Memory::{VirtualProtect, PAGE_READWRITE};

    let slot = (base + ds.single_slot_at) as *mut usize;
    let expected = base + ds.single_emitter;
    // SAFETY: `slot` is inside the mapped title image before title execution begins.
    unsafe {
        if std::ptr::read_volatile(slot) != expected {
            tracing::warn!(
                "PS5 rumble curve: not installed (vtable entry does not match expected emitter)"
            );
            return false;
        }
        RUMBLE_DUAL_EMITTER.store(base + ds.dual_emitter, Ordering::Release);
        RUMBLE_DUAL_TABLE.store(base + ds.dual_table_at, Ordering::Release);
        let mut old = 0;
        if VirtualProtect(
            slot.cast(),
            std::mem::size_of::<usize>(),
            PAGE_READWRITE,
            &mut old,
        ) == 0
        {
            tracing::warn!("PS5 rumble curve: not installed (could not make vtable slot writable)");
            return false;
        }
        std::ptr::write_volatile(slot, ps5_single_rumble as *const () as usize);
        let _ = VirtualProtect(slot.cast(), std::mem::size_of::<usize>(), old, &mut old);
    }
    true
}

#[cfg(not(windows))]
unsafe fn install_ps5_rumble(_base: usize, _ds: &DualSense) -> bool {
    false
}

// ============================================================================
// 2. PS5 R2 vehicle throttle notch
// ============================================================================

const NOTCH_SOURCE: u32 = 1_937_662_562;
const SOURCE_TYPE: u32 = 3_185_043_843;

static NOTCH_LOG: AtomicBool = AtomicBool::new(false);
static NOTCH_RECORDED: AtomicU32 = AtomicU32::new(0xbf80_0000); // -1.0f32
static NOTCH_LAST_LOG: AtomicU32 = AtomicU32::new(u32::MAX);

static ADDR_PRODUCER: AtomicUsize = AtomicUsize::new(0);
static ADDR_PLAYER_VEHICLE: AtomicUsize = AtomicUsize::new(0);
static ADDR_CONTROL_MODE: AtomicUsize = AtomicUsize::new(0);
static ADDR_PROFILE_CHOOSER: AtomicUsize = AtomicUsize::new(0);
static ADDR_PRODUCER_GATE: AtomicUsize = AtomicUsize::new(0);
static ADDR_SOURCE_FIND: AtomicUsize = AtomicUsize::new(0);
static ADDR_SOURCE_GET: AtomicUsize = AtomicUsize::new(0);
static ADDR_COMPONENT_12: AtomicUsize = AtomicUsize::new(0);
static ADDR_COMPONENT_17: AtomicUsize = AtomicUsize::new(0);

type ProducerFn = unsafe extern "system" fn(usize, usize) -> u8;
type LookupFn = unsafe extern "system" fn(u32) -> usize;
type ModeFn = unsafe extern "system" fn(usize) -> u32;
type ChooserFn = unsafe extern "system" fn(usize, *mut u32, *mut u32, u8) -> u64;
type GateFn = unsafe extern "system" fn(u32, u64, u8) -> u8;
type FindFn = unsafe extern "system" fn(usize, *mut [u8; 4], u32) -> u64;
type GetFn = unsafe extern "system" fn(usize, *mut [usize; 2], *const [u8; 4]) -> u64;
type IsTypeFn = unsafe extern "system" fn(usize, u32) -> u8;
type SetKeyFn = unsafe extern "system" fn(usize, u32);

fn decide_notch(class: u8, gated: bool, geared: bool, throttle: f32, recorded: &mut f32) -> bool {
    if !gated {
        return false;
    }
    if (9..=11).contains(&class) {
        return true;
    }
    if geared {
        *recorded = throttle;
        return true;
    }
    if *recorded + 0.1 > throttle && throttle > *recorded - 0.1 {
        return true;
    }
    *recorded = -1.0;
    false
}

fn read_right_trigger() -> f32 {
    let pad = larp_hle::modules::gameinput::active_pad();
    if pad == 0 {
        return -1.0;
    }
    // SAFETY: `pad` is the live title pad object recorded by `apply_hook`; +0x4c holds R2.
    let v = unsafe { std::ptr::read_unaligned((pad + 0x4c) as *const f32) };
    if v.is_finite() {
        v.clamp(-1.0, 1.0)
    } else {
        -1.0
    }
}

unsafe extern "system" fn vehicle_producer_hook(owner: usize, player: usize) -> u8 {
    let producer_addr = ADDR_PRODUCER.load(Ordering::Acquire);
    if producer_addr == 0 {
        return 0;
    }
    // SAFETY: `producer_addr` is the original vehicle trigger producer verified at install.
    let original: ProducerFn = unsafe { std::mem::transmute(producer_addr) };
    let result = unsafe { original(owner, player) };
    // SAFETY: runs on the title's simulation thread right after the original producer.
    unsafe { apply_vehicle_notch(owner, player) };
    result
}

unsafe fn apply_vehicle_notch(owner: usize, player: usize) {
    if owner == 0 || player == 0 {
        return;
    }
    let player_vehicle_addr = ADDR_PLAYER_VEHICLE.load(Ordering::Acquire);
    let control_mode_addr = ADDR_CONTROL_MODE.load(Ordering::Acquire);
    let chooser_addr = ADDR_PROFILE_CHOOSER.load(Ordering::Acquire);
    let gate_addr = ADDR_PRODUCER_GATE.load(Ordering::Acquire);
    let find_addr = ADDR_SOURCE_FIND.load(Ordering::Acquire);
    let get_addr = ADDR_SOURCE_GET.load(Ordering::Acquire);
    let comp12_addr = ADDR_COMPONENT_12.load(Ordering::Acquire);
    let comp17_addr = ADDR_COMPONENT_17.load(Ordering::Acquire);
    if player_vehicle_addr == 0
        || control_mode_addr == 0
        || chooser_addr == 0
        || gate_addr == 0
        || find_addr == 0
        || get_addr == 0
        || comp12_addr == 0
        || comp17_addr == 0
    {
        return;
    }

    // SAFETY: mirrors the PS5 `sub_5B32C20` vehicle notch block using verified build RVAs.
    unsafe {
        let player_vehicle: LookupFn = std::mem::transmute(player_vehicle_addr);
        let control_mode: ModeFn = std::mem::transmute(control_mode_addr);
        let profile_chooser: ChooserFn = std::mem::transmute(chooser_addr);
        let producer_gate: GateFn = std::mem::transmute(gate_addr);
        let source_find: FindFn = std::mem::transmute(find_addr);
        let source_get: GetFn = std::mem::transmute(get_addr);
        let component_12: LookupFn = std::mem::transmute(comp12_addr);
        let component_17: LookupFn = std::mem::transmute(comp17_addr);

        let player_id = std::ptr::read_unaligned((player + 156) as *const u32);
        let holder = player_vehicle(player_id);
        if holder == 0 || (std::ptr::read_unaligned((holder + 16) as *const u8) & 0x20) == 0 {
            return;
        }
        let vehicle = std::ptr::read_unaligned((holder + 2200) as *const usize);
        if vehicle == 0 {
            return;
        }
        let class = std::ptr::read_unaligned((vehicle + 250) as *const u8);
        if class == 8 {
            return;
        }
        let vehicle_id = std::ptr::read_unaligned((vehicle + 156) as *const u32);
        let mode = control_mode(player);
        let simple = (mode & !2) == 0 || mode == 3;
        let (mut key, mut other) = (0u32, 0u32);
        profile_chooser(vehicle, &mut key, &mut other, u8::from(simple));
        let gate = producer_gate(player_id, u64::from(vehicle_id), class) != 0;
        let flagged = match component_12(vehicle_id) {
            0 => true,
            c => std::ptr::read_unaligned((c + 0x14d) as *const u8) != 0,
        };
        let geared = match component_17(vehicle_id) {
            0 => false,
            c => {
                std::ptr::read_unaligned((c + 0x5d0) as *const u16) != 0xffff
                    && std::ptr::read_unaligned((c + 0x5d8) as *const u16) != 0xffff
            }
        };
        let throttle = read_right_trigger();
        let mut recorded = f32::from_bits(NOTCH_RECORDED.load(Ordering::Relaxed));
        let apply = decide_notch(class, gate && flagged, geared, throttle, &mut recorded);
        NOTCH_RECORDED.store(recorded.to_bits(), Ordering::Relaxed);

        let registry = owner + 704;
        let mut handle = [0u8; 4];
        source_find(registry, &mut handle, NOTCH_SOURCE);
        if handle[2] == 0 || u16::from_le_bytes([handle[0], handle[1]]) == 0 {
            return;
        }
        let key_handle = [handle[0], handle[1], handle[2], 0];
        let mut got = [0usize; 2];
        source_get(registry, &mut got, &key_handle);
        let (refs, source) = (got[0], got[1]);
        if source == 0 {
            return;
        }
        let table = std::ptr::read_unaligned(source as *const *const usize);
        let is_type: IsTypeFn = std::mem::transmute(std::ptr::read_unaligned(table));
        let busy = &*((owner + 744) as *const AtomicI32);
        if is_type(source, SOURCE_TYPE) != 0 {
            busy.fetch_add(1, Ordering::SeqCst);
            (*(refs as *const AtomicI32)).fetch_sub(1, Ordering::SeqCst);
            if apply {
                let set_key: SetKeyFn =
                    std::mem::transmute(std::ptr::read_unaligned(table.add(10)));
                set_key(source, key);
            } else {
                std::ptr::write_unaligned((source + 24) as *mut u8, 0);
            }
            busy.fetch_sub(1, Ordering::SeqCst);
        } else {
            (*(refs as *const AtomicI32)).fetch_sub(1, Ordering::SeqCst);
        }

        if NOTCH_LOG.load(Ordering::Relaxed) {
            let state = u32::from(class)
                | (u32::from(gate) << 8)
                | (u32::from(flagged) << 9)
                | (u32::from(geared) << 10)
                | (u32::from(apply) << 11)
                | ((key & 0xfff) << 12);
            if NOTCH_LAST_LOG.swap(state, Ordering::Relaxed) != state {
                tracing::info!(
                    class,
                    gate,
                    flagged,
                    geared,
                    throttle,
                    recorded,
                    apply,
                    key = format_args!("{key:#010x}"),
                    "R2 notch (PS5 vehicle block)"
                );
            }
        }
    }
}

unsafe fn install_vehicle_notch(base: usize, ds: &DualSense) -> bool {
    ADDR_PRODUCER.store(base + ds.producer, Ordering::Release);
    ADDR_PLAYER_VEHICLE.store(base + ds.player_vehicle, Ordering::Release);
    ADDR_CONTROL_MODE.store(base + ds.control_mode, Ordering::Release);
    ADDR_PROFILE_CHOOSER.store(base + ds.profile_chooser, Ordering::Release);
    ADDR_PRODUCER_GATE.store(base + ds.producer_gate, Ordering::Release);
    ADDR_SOURCE_FIND.store(base + ds.source_find, Ordering::Release);
    ADDR_SOURCE_GET.store(base + ds.source_get, Ordering::Release);
    ADDR_COMPONENT_12.store(base + ds.component_12, Ordering::Release);
    ADDR_COMPONENT_17.store(base + ds.component_17, Ordering::Release);
    NOTCH_LOG.store(env_enabled("LARP_PAD_EFFECTS_LOG"), Ordering::Relaxed);

    // SAFETY: `producer_call` is a verified 5-byte `E8 rel32` call site in mapped title code.
    match unsafe {
        call_site(
            base + ds.producer_call.rva,
            &ds.producer_call.bytes,
            vehicle_producer_hook as *const () as usize,
        )
    } {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("R2 notch: not installed ({e})");
            false
        }
    }
}

// ============================================================================
// 3. PS5 DualSense actuator audio haptics (`PadHaptics` submix -> WASAPI ch 3-4)
// ============================================================================

const GROUP_SIZE: usize = 0x820;
const GROUP_COUNT: usize = 0x14;
const GROUPS: usize = 0x18;
const GROUP_BUFFERS: usize = 0x670;
const GROUP_CHANNELS: usize = 0x7d0;
const GROUP_OUTPUT: usize = 0x7b0;
const GROUP_SENDS: usize = 0x7cc;

const HAPTICS_FRAME: usize = 256;
const HAPTICS_RATE: u32 = 48_000;
const HAPTICS_RING: usize = 4096;
const HAPTICS_BACKLOG: usize = 2048;
const DEFAULT_HAPTICS_GAIN_DB: f32 = 8.0;

static ADDR_OUTPUT_STEP_ORIG: AtomicUsize = AtomicUsize::new(0);
static ADDR_MIX_MANAGER_PTR: AtomicUsize = AtomicUsize::new(0);
static ADDR_PAD_HAPTICS_ID: AtomicUsize = AtomicUsize::new(0);
static HAPTICS_LOG: AtomicBool = AtomicBool::new(false);
static HAPTICS_DESCRIBED: AtomicBool = AtomicBool::new(false);
static HAPTICS_GAIN: AtomicU32 = AtomicU32::new(0);

struct HapticsRing {
    data: Box<[[f32; 2]]>,
    start: usize,
    len: usize,
    frames: u64,
    dropped: u64,
    peak: f32,
}

impl HapticsRing {
    fn new(capacity: usize) -> Self {
        Self {
            data: vec![[0.0; 2]; capacity].into_boxed_slice(),
            start: 0,
            len: 0,
            frames: 0,
            dropped: 0,
            peak: 0.0,
        }
    }

    fn push(&mut self, left: &[f32], right: &[f32]) {
        let cap = self.data.len();
        for (&l, &r) in left.iter().zip(right) {
            if self.len == cap {
                self.start = (self.start + 1) % cap;
                self.len -= 1;
                self.dropped += 1;
            }
            self.data[(self.start + self.len) % cap] = [l, r];
            self.len += 1;
            self.peak = self.peak.max(l.abs()).max(r.abs());
        }
        self.frames += 1;
    }

    fn pop_into(&mut self, out: &mut [[f32; 2]]) -> usize {
        let n = out.len().min(self.len);
        let cap = self.data.len();
        for (i, o) in out[..n].iter_mut().enumerate() {
            *o = self.data[(self.start + i) % cap];
        }
        self.start = (self.start + n) % cap;
        self.len -= n;
        n
    }

    fn trim(&mut self, max: usize) {
        if self.len > max {
            let extra = self.len - max;
            self.start = (self.start + extra) % self.data.len();
            self.len = max;
            self.dropped += extra as u64;
        }
    }

    fn clear(&mut self) {
        self.start = 0;
        self.len = 0;
    }
}

static HAPTICS_STATE: std::sync::Mutex<Option<HapticsRing>> = std::sync::Mutex::new(None);

fn haptics_lock() -> std::sync::MutexGuard<'static, Option<HapticsRing>> {
    HAPTICS_STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn interleave_actuators(frames: &[[f32; 2]], gain: f32, channels: usize, out: &mut [f32]) {
    out.fill(0.0);
    if channels < 4 {
        return;
    }
    for (frame, o) in frames.iter().zip(out.chunks_exact_mut(channels)) {
        o[2] = (frame[0] * gain).clamp(-1.0, 1.0);
        o[3] = (frame[1] * gain).clamp(-1.0, 1.0);
    }
}

fn haptics_gain_from_env() -> f32 {
    let db = std::env::var("LARP_HAPTICS_GAIN_DB")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|db| db.is_finite())
        .unwrap_or(DEFAULT_HAPTICS_GAIN_DB);
    10f32.powf(db / 20.0)
}

unsafe fn pad_haptics_group() -> Option<usize> {
    let manager_ptr = ADDR_MIX_MANAGER_PTR.load(Ordering::Acquire);
    let id_ptr = ADDR_PAD_HAPTICS_ID.load(Ordering::Acquire);
    if manager_ptr == 0 || id_ptr == 0 {
        return None;
    }
    // SAFETY: globals inside the mapped title image; valid while the audio mixer runs.
    unsafe {
        let manager = std::ptr::read_volatile(manager_ptr as *const usize);
        if manager == 0 {
            return None;
        }
        let id = std::ptr::read_volatile(id_ptr as *const u16);
        let count = std::ptr::read_volatile((manager + GROUP_COUNT) as *const u32);
        let groups = std::ptr::read_volatile((manager + GROUPS) as *const usize);
        (id != 0xffff && u32::from(id) < count && groups != 0)
            .then(|| groups + usize::from(id) * GROUP_SIZE)
    }
}

unsafe fn take_haptics_frame(group: usize) {
    // SAFETY: `group` is the live `PadHaptics` software submix group on the mixer thread.
    unsafe {
        let channels = std::ptr::read_volatile((group + GROUP_CHANNELS) as *const u32) as usize;
        let buffers = (group + GROUP_BUFFERS) as *const *const f32;
        if HAPTICS_LOG.load(Ordering::Relaxed) && !HAPTICS_DESCRIBED.swap(true, Ordering::Relaxed) {
            tracing::info!(
                group = format_args!("{group:#x}"),
                channels,
                output = format_args!(
                    "{:#x}",
                    std::ptr::read_volatile((group + GROUP_OUTPUT) as *const usize)
                ),
                sends = std::ptr::read_volatile((group + GROUP_SENDS) as *const u32),
                "haptics: first PadHaptics frame"
            );
        }
        if channels == 0 {
            return;
        }
        let left = *buffers;
        let right = if channels >= 2 { *buffers.add(1) } else { left };
        if left.is_null() || right.is_null() {
            return;
        }
        let left = std::slice::from_raw_parts(left, HAPTICS_FRAME);
        let right = std::slice::from_raw_parts(right, HAPTICS_FRAME);
        if let Some(ring) = haptics_lock().as_mut() {
            ring.push(left, right);
        }
    }
}

unsafe extern "system" fn mix_output_step_hook(group: usize) {
    // SAFETY: called at the entry of `aud_mix_group_output_step` on the mixer thread.
    unsafe {
        if pad_haptics_group() == Some(group) {
            take_haptics_frame(group);
        }
        let orig = ADDR_OUTPUT_STEP_ORIG.load(Ordering::Acquire);
        if orig != 0 {
            let func: unsafe extern "system" fn(usize) = std::mem::transmute(orig);
            func(group);
        }
    }
}

#[cfg(windows)]
unsafe fn install_haptics(base: usize, ds: &DualSense) -> bool {
    ADDR_MIX_MANAGER_PTR.store(base + ds.mix_manager_ptr_at, Ordering::Release);
    ADDR_PAD_HAPTICS_ID.store(base + ds.pad_haptics_id_at, Ordering::Release);
    HAPTICS_LOG.store(env_enabled("LARP_HAPTICS_LOG"), Ordering::Relaxed);
    HAPTICS_GAIN.store(haptics_gain_from_env().to_bits(), Ordering::Relaxed);
    *haptics_lock() = Some(HapticsRing::new(HAPTICS_RING));

    // SAFETY: `mix_output_step` is a verified 17-byte position-independent prologue.
    let placed = unsafe {
        detour(
            base + ds.mix_output_step.rva,
            ds.mix_output_step.entry,
            ds.mix_output_step.rip_relative,
            mix_output_step_hook as *const () as usize,
            &ADDR_OUTPUT_STEP_ORIG,
        )
    };
    if let Err(e) = placed {
        tracing::warn!("haptics: not installed ({e})");
        *haptics_lock() = None;
        return false;
    }

    if let Err(e) = std::thread::Builder::new()
        .name("larp-dualsense-haptics".into())
        .spawn(player::run)
    {
        tracing::warn!(error = %e, "haptics: player thread did not start");
        return false;
    }
    true
}

#[cfg(not(windows))]
unsafe fn install_haptics(_base: usize, _ds: &DualSense) -> bool {
    false
}

#[cfg(windows)]
mod player {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use windows::core::GUID;
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{
        eRender, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
        STGM_READ,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;

    use super::{
        haptics_lock, interleave_actuators, HAPTICS_BACKLOG, HAPTICS_GAIN, HAPTICS_LOG,
        HAPTICS_RATE,
    };

    const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    const BUFFER_HNS: i64 = 400_000;
    const TARGET_FRAMES: u32 = HAPTICS_RATE / 1000 * 25;
    const FLOAT_TAG: u16 = 3;
    const EXTENSIBLE_TAG: u16 = 0xfffe;
    const FLOAT_SUBTYPE: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

    pub fn run() {
        // SAFETY: initializes COM MTA on our dedicated background playback thread.
        if let Err(e) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok() {
            tracing::warn!(error = %e, "haptics: COM init failed; actuator audio disabled");
            return;
        }
        let mut announced = false;
        loop {
            // SAFETY: enumerates active audio endpoints and opens the 4-channel DualSense device.
            match unsafe { find_endpoint() } {
                Ok(Some((device, name))) => {
                    announced = false;
                    // SAFETY: `device` is a valid active `IMMDevice`.
                    if let Err(e) = unsafe { play(&device, &name) } {
                        tracing::warn!(
                            error = %e,
                            "haptics: playback stopped; rescanning for DualSense audio endpoint"
                        );
                    }
                }
                Ok(None) if !announced => {
                    tracing::debug!(
                        "haptics: no 4-channel DualSense USB audio endpoint present (rescanning every 3s)"
                    );
                    announced = true;
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "haptics: could not enumerate audio endpoints")
                }
            }
            if let Some(ring) = haptics_lock().as_mut() {
                ring.clear();
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    }

    pub(super) fn is_dualsense_endpoint(name: &str) -> bool {
        name.contains("DualSense") || name.contains("Wireless Controller")
    }

    unsafe fn find_endpoint() -> windows::core::Result<Option<(IMMDevice, String)>> {
        // SAFETY: standard WASAPI endpoint enumeration with properly freed COM/mix-format allocations.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let list = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..list.GetCount()? {
                let device = list.Item(i)?;
                let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
                    continue;
                };
                let Ok(mut value) = store.GetValue(&FRIENDLY_NAME) else {
                    continue;
                };
                let inner = &value.Anonymous.Anonymous;
                let name = if inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null() {
                    inner.Anonymous.pwszVal.to_string().unwrap_or_default()
                } else {
                    String::new()
                };
                let _ = PropVariantClear(&mut value);
                if !is_dualsense_endpoint(&name) {
                    continue;
                }
                let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
                let format = client.GetMixFormat()?;
                let channels = (*format).nChannels;
                CoTaskMemFree(Some(format as *const _));
                if channels == 4 {
                    return Ok(Some((device, name)));
                }
            }
            Ok(None)
        }
    }

    unsafe fn play(device: &IMMDevice, name: &str) -> windows::core::Result<()> {
        // SAFETY: shared-mode WASAPI render loop writing only between `GetBuffer` and `ReleaseBuffer`.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let f = *format;
            let float = f.wFormatTag == FLOAT_TAG
                || (f.wFormatTag == EXTENSIBLE_TAG && f.cbSize >= 22 && {
                    let sub = (format as *const u8)
                        .add(24)
                        .cast::<GUID>()
                        .read_unaligned();
                    sub == FLOAT_SUBTYPE
                });
            let channels = usize::from(f.nChannels);
            let rate = f.nSamplesPerSec;
            let bits = f.wBitsPerSample;
            let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, BUFFER_HNS, 0, format, None);
            CoTaskMemFree(Some(format as *const _));
            init?;
            if !((float && bits == 32) || (!float && bits == 16)) {
                tracing::warn!(
                    bits,
                    float,
                    "haptics: unsupported DualSense mix format; actuator audio disabled"
                );
                return Ok(());
            }
            if rate != HAPTICS_RATE {
                tracing::warn!(
                    rate,
                    "haptics: DualSense audio endpoint is not 48 kHz; haptics pitch will shift"
                );
            }
            let size = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            client.Start()?;
            tracing::info!(
                name,
                channels,
                rate,
                bits,
                buffer = size,
                "haptics: streaming PadHaptics submix to DualSense channels 3 and 4"
            );
            let target = TARGET_FRAMES.min(size);
            let mut frames = vec![[0f32; 2]; size as usize];
            let mut mixed = vec![0f32; size as usize * channels];
            let mut logged = Instant::now();
            let (mut played, mut starved) = (0u64, 0u64);
            loop {
                std::thread::sleep(Duration::from_millis(3));
                let padding = client.GetCurrentPadding()?;
                if padding >= target {
                    continue;
                }
                let want = (target - padding) as usize;
                let (got, stats) = {
                    let mut guard = haptics_lock();
                    let Some(ring) = guard.as_mut() else {
                        return Ok(());
                    };
                    ring.trim(HAPTICS_BACKLOG);
                    let got = ring.pop_into(&mut frames[..want]);
                    let stats = (ring.frames, ring.dropped, ring.peak);
                    if HAPTICS_LOG.load(Ordering::Relaxed)
                        && logged.elapsed() >= Duration::from_secs(5)
                    {
                        ring.frames = 0;
                        ring.dropped = 0;
                        ring.peak = 0.0;
                    }
                    (got, stats)
                };
                if got > 0 {
                    let data = render.GetBuffer(got as u32)?;
                    let gain = f32::from_bits(HAPTICS_GAIN.load(Ordering::Relaxed));
                    let out = &mut mixed[..got * channels];
                    interleave_actuators(&frames[..got], gain, channels, out);
                    if float {
                        std::ptr::copy_nonoverlapping(out.as_ptr(), data.cast::<f32>(), out.len());
                    } else {
                        let data = std::slice::from_raw_parts_mut(data.cast::<i16>(), out.len());
                        for (d, &s) in data.iter_mut().zip(out.iter()) {
                            *d = (s * 32767.0) as i16;
                        }
                    }
                    render.ReleaseBuffer(got as u32, 0)?;
                    played += got as u64;
                } else if padding == 0 {
                    starved += 1;
                }
                if HAPTICS_LOG.load(Ordering::Relaxed) && logged.elapsed() >= Duration::from_secs(5)
                {
                    let secs = logged.elapsed().as_secs_f32();
                    tracing::info!(
                        mixer_frames_per_s = stats.0 as f32 / secs,
                        dropped = stats.1,
                        peak_db = 20.0 * stats.2.max(1e-9).log10(),
                        played_per_s = played as f32 / secs,
                        starved,
                        "haptics: levels"
                    );
                    logged = Instant::now();
                    played = 0;
                    starved = 0;
                }
            }
        }
    }
}

// ============================================================================
// Installer entry point
// ============================================================================

pub fn install(blake3_hex: &str, base: usize) {
    if !larp_hle::modules::gameinput::dualsense_effects_enabled() {
        return;
    }
    let Some(ds) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.dualsense.as_ref()) else {
        tracing::warn!("hook: none for this build (DualSense PS5 rumble/notch/haptics)");
        return;
    };

    // SAFETY: mapped title image at `base`, before any title thread runs.
    let rumble_ok = !env_disabled("LARP_PS5_RUMBLE") && unsafe { install_ps5_rumble(base, ds) };
    let notch_ok =
        !env_disabled("LARP_VEHICLE_NOTCH") && unsafe { install_vehicle_notch(base, ds) };
    let haptics_ok = !env_disabled("LARP_DS_HAPTICS") && unsafe { install_haptics(base, ds) };

    tracing::debug!(
        ps5_rumble = rumble_ok,
        vehicle_notch = notch_ok,
        haptics = haptics_ok,
        "hook: PS5 DualSense motor curve, vehicle R2 notch, and PadHaptics haptics active"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps5_rumble_split_matches_ps5_curve() {
        assert_eq!(ps5_rumble_split(0.0), (0.0, 0.0));
        assert_eq!(ps5_rumble_split(-1.0), (0.0, 0.0));
        let (l, s) = ps5_rumble_split(0.05);
        assert_eq!(l, 0.0);
        assert!((s - 0.708_333).abs() < 1e-4);
        let (l, s) = ps5_rumble_split(0.5);
        assert!((l - 0.5375).abs() < 1e-6);
        assert_eq!(s, 0.0);
        let (l, s) = ps5_rumble_split(2.0);
        assert!((l - 1.0).abs() < 1e-6);
        assert_eq!(s, 1.0);
    }

    #[test]
    fn vehicle_notch_decisions() {
        let mut r = -1.0;
        assert!(!decide_notch(0, false, true, 0.5, &mut r));
        assert_eq!(r, -1.0);
        assert!(decide_notch(10, true, false, 0.9, &mut r));
        assert_eq!(r, -1.0);
        assert!(decide_notch(0, true, true, 0.4, &mut r));
        assert_eq!(r, 0.4);
        assert!(decide_notch(0, true, false, 0.45, &mut r));
        assert!(decide_notch(0, true, false, 0.35, &mut r));
        assert!(!decide_notch(0, true, false, 0.55, &mut r));
        assert_eq!(r, -1.0);
        assert!(!decide_notch(0, true, false, 0.0, &mut r));
        assert!(decide_notch(0, true, false, -1.0, &mut r));
    }

    #[test]
    fn haptics_ring_and_interleave() {
        let mut r = HapticsRing::new(4);
        r.push(&[1.0, 2.0, 3.0], &[-1.0, -2.0, -3.0]);
        r.push(&[4.0, 5.0], &[-4.0, -5.0]);
        assert_eq!(r.dropped, 1);
        assert_eq!(r.frames, 2);
        assert_eq!(r.peak, 5.0);
        let mut out = [[0.0; 2]; 8];
        assert_eq!(r.pop_into(&mut out), 4);
        assert_eq!(
            out[..4],
            [[2.0, -2.0], [3.0, -3.0], [4.0, -4.0], [5.0, -5.0]]
        );
        assert_eq!(r.pop_into(&mut out), 0);
        r.push(&[1.0, 2.0, 3.0], &[0.0; 3]);
        r.trim(1);
        assert_eq!(r.pop_into(&mut out), 1);
        assert_eq!(out[0], [3.0, 0.0]);

        let mut interleaved = [9.0f32; 8];
        interleave_actuators(&[[0.1, -0.2], [0.5, 0.9]], 2.0, 4, &mut interleaved);
        assert_eq!(interleaved, [0.0, 0.0, 0.2, -0.4, 0.0, 0.0, 1.0, 1.0]);
        let mut stereo = [9.0f32; 4];
        interleave_actuators(&[[0.1, 0.2], [0.3, 0.4]], 1.0, 2, &mut stereo);
        assert_eq!(stereo, [0.0; 4]);
    }

    #[cfg(windows)]
    #[test]
    fn dualsense_audio_endpoint_names() {
        assert!(player::is_dualsense_endpoint(
            "Speakers (DualSense Wireless Controller)"
        ));
        assert!(player::is_dualsense_endpoint(
            "Speakers (Wireless Controller)"
        ));
        assert!(!player::is_dualsense_endpoint(
            "Speakers (Realtek(R) Audio)"
        ));
    }
}
