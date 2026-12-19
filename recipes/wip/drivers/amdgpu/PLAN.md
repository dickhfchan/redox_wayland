# amdgpu for Redox: native Rust driver for AMD GCN, Southern Islands first

Status: M0 host-testable part done (logic crate: VBIOS/VFCT parsing, ATOM
interpreter, FirmwareInfo/ASIC_Init, SI POST detection; `amdgpud` M0 skeleton).
M2/M3 host-testable logic done (VRAM/GTT allocator, GMC v6 layout and
register lists, SI PTE/PDE + page-table builder, IH ring, fences, GEM_CREATE
validation, MC firmware header + microcode upload, register-step executor,
VRAM test plan). M1 display logic is host-tested. On hardware (VFIO,
2026-12-13): M0 and M2 pass (VBIOS from VFCT, ASIC_Init, MC microcode,
VRAM test, GART). M3 on hardware: run 1 (HPD test interrupt) brought up MSI, the IH ring
through the GART and its registers, but HPD pin 0 never fired (no connector
on the Mac Pro's second D300). Run 2 (DMA fence + TRAP) passes: fence
written, IV src 224, MSI delivered, three fences in one submission, clean
stop. M3 is done on hardware.

## 1. Goal and fixed decisions

- Target hardware: Mac Pro 2013 (MacPro6,1), 2x FirePro D300 = **Pitcairn**
  (`1002:6810`, subsystem `106b:012b`, rev 0x00), GCN 1.0, "SI" in Linux.
  2 GiB GDDR5 (256-bit), 256 MiB BAR0 (VRAM aperture), 256 KiB BAR2 (MMIO),
  BAR4 I/O, 128 KiB expansion ROM BAR (disabled).
- A **native Rust daemon** (`amdgpud`) ported from Linux `amdgpu`, structured
  like amdgpu's IP-block design (one module per IP block behind a common
  trait) so CIK/VI/... can be added later.
- It serves the **amdgpu DRM uAPI** so that libdrm_amdgpu, radeonsi and RADV
  run unchanged.
- Hardware testing: VFIO passthrough of `0000:02:00.0` (host `card1`, headless)
  into a Redox QEMU VM, run by the user.

What Linux does on this machine today (from `dmesg`, read-only): IP blocks
`si_common, gmc_v6_0, si_ih, gfx_v6_0, si_dma, si_dpm, dm (DC on DCE 6.0),
uvd_v3_1, vce_v1_0`; "Fetched VBIOS from VFCT"; ATOM BIOS `113-C4012PA-012`
(2016/08/26); VM 256 GB, 2 levels; VRAM at MC 0xF400000000; GART 1 GiB at MC 0.

## 2. How DRM ioctls reach a driver on Redox (this tree)

- A graphics driver registers a scheme `display.<name>` through
  `driver-graphics` (`recipes/core/base/source/drivers/graphics/driver-graphics`).
  libdrm (`recipes/libs/libdrm/redox.patch`) opens `/scheme/display.<driver>/<vt>`
  and treats it as both card and render node.
- `ioctl(fd, DRM_IOCTL_*)` is handled in **relibc**
  (`src/header/sys_ioctl/redox/drm.rs`): it matches the DRM ioctl **nr only**
  (`func: u8`), serialises the argument with `redox-ioctl`'s
  `define_ioctl_data!` (flat struct + one level of counted arrays copied
  inline) and sends it with `sys_call_rw(fd, buf, flags, &[nr])`.
- The driver receives it in `GraphicsAdapter::driver_ioctl(client, cmd, payload)`
  for `cmd >= DRM_COMMAND_BASE (0x40)`; generic/KMS ioctls are handled by
  `driver-graphics` itself. GEM mmap uses a fake offset
  (`handle * MAP_FAKE_OFFSET_MULTIPLIER`) resolved in `mmap_prep`.
  virtio-gpud's virgl support is the precedent (`virtio-gpud/src/virgl.rs`).

Consequences for amdgpu (all need changes outside this directory, in
relibc + redox-ioctl + driver-graphics + libdrm):

1. **Number collision.** amdgpu's driver ioctls are `0x40 + 0x00..0x15`;
   virtio-gpu's are `0x41..0x4b`. relibc dispatches on nr alone, so it must
   learn the driver behind the fd (cache `DRM_IOCTL_VERSION.name` or the
   scheme name from `fpath`, per fd) and pick the marshaller per driver.
2. **Nested pointers.** `DRM_AMDGPU_CS` passes an array of pointers to chunks,
   each with a pointer to chunk data; `DRM_AMDGPU_INFO` has a `return_pointer`
   plus sub-query unions; `BO_LIST` has a strided array; `WAIT_FENCES` and the
   syncobj ioctls have handle arrays. `define_ioctl_data!` handles one level
   only. Plan: hand-written marshallers in relibc that flatten these into a
   self-describing wire format (header + chunk table + payloads), and a
   matching **pure-Rust decoder in `amdgpu-logic`** (host-tested, treats every
   length/offset as hostile).
3. **Generic ioctls missing in driver-graphics**: `GET_CLIENT`, `GEM_FLINK`,
   `GEM_OPEN`, and the whole `SYNCOBJ_*` family (needed by RADV; also by
   radeonsi for fences). These are generic DRM, so they belong in
   driver-graphics (with a driver hook for fence signalling), not in amdgpud.
4. libdrm: build with `-Damdgpu=enabled` (installs `libdrm_amdgpu` and
   `amdgpu.ids`). Mesa: add `radeonsi` to gallium drivers and `amd` to
   vulkan drivers (see risk R3 about LLVM).

## 3. Licensing of the Linux sources being ported

Checked in a sparse clone of torvalds/linux at
`239844758791b9204d574c61f67b87e9a08c6b43` (2026-12-12):

- Every file under `drivers/gpu/drm/amd/amdgpu/` that this plan uses carries
  the **MIT/X11 permission notice** (no SPDX line) or `SPDX: MIT` or
  `GPL-2.0 OR MIT`: `amdgpu_bios.c, atom.c, amdgpu_atombios.c, si.c,
  gmc_v6_0.c, gfx_v6_0.c, si_dma.c, si_ih.c, dce_v6_0.c, amdgpu_drv.c,
  amdgpu_kms.c, amdgpu_cs.c, amdgpu_gem.c, amdgpu_vm.c, amdgpu_vm_pt.c
  (GPL-2.0 OR MIT), amdgpu_ring.c, amdgpu_fence.c, amdgpu_ucode.c,
  amdgpu_gart.c, amdgpu_ttm.c, amdgpu_ib.c, amdgpu_ctx.c, amdgpu_bo_list.c,
  amdgpu_irq.c, amdgpu_ih.c, amdgpu_device.c, amdgpu_object.c,
  amdgpu_vram_mgr.c, uvd_v3_1.c, vce_v1_0.c (SPDX MIT), sid.h, si_enums.h`.
- `drivers/gpu/drm/amd/include/` (atombios.h, asic_reg/...): MIT.
- `drivers/gpu/drm/amd/pm/legacy-dpm/` (si_dpm.c, si_smc.c, legacy_dpm.c,
  sislands_smc.h, ppsmc.h): MIT. `display/dc/dce60/`: MIT.
- `include/uapi/drm/amdgpu_drm.h` and `drm.h`: MIT.
- GPL-only exceptions found: `amdgpu_atpx_handler.c` (PowerXpress, laptops),
  `amdgpu_vkms.c/.h`. Not needed.
- Not ported, re-implemented instead: DRM core / TTM / drm_mm / dma-fence /
  drm_syncobj / GPU scheduler (mixed licences, and Linux-kernel-shaped);
  Redox equivalents live in driver-graphics and amdgpud.

**Finding:** porting amdgpu's SI code to an MIT Redox driver is licence-
compatible. Keep the MIT notice ("Copyright 20xx Advanced Micro Devices,
Inc." + permission text) in a `LICENSE-AMD` / per-module header wherever code
is translated closely, and record the source file/function per module (done
in module docs). The GPL code paths must not be consulted while writing.

## 4. Architecture

```
recipes/wip/drivers/amdgpu/
  PLAN.md
  source/logic/     amdgpu-logic: no_std, no deps, host `cargo test`
                    (parsers, address math, packet encoders, ioctl decoders)
  source/amdgpud/   the daemon (M0 skeleton): pcid attach, MMIO BAR, VBIOS
                    acquisition, POST; later IRQ, DMA, GraphicsAdapter, IP blocks
  recipe.toml       (later, not cooked yet)
```

Note: the repo `.gitignore` ignores every `source` directory, so files under
`source/` must be added with `git add -f` (as `virgl-test` did in 7edf8baa8).

- `amdgpu-logic` holds everything that can be tested without hardware,
  including IP-block logic written against a `RegisterIo` trait
  (`rreg32/wreg32`, indexed `SMC/PCIE/MC` access) so host tests drive it with
  a recording mock register file and check exact write sequences.
- `amdgpud` implements `trait IpBlock { kind(); early_init; sw_init;
  hw_init; late_init; hw_fini; suspend; resume; is_idle; wait_for_idle;
  soft_reset; set_clockgating; set_powergating }`, mirroring
  `amd_ip_funcs`, plus `trait Asic` (`si.c`: `read_register` whitelist,
  `reset`, `get_xclk`, `read_bios_from_rom`, `set_ip_blocks`). Family SI
  provides `Common, GmcV6, IhSi, GfxV6, DmaSi, SmuSi, DceV6, UvdV3_1, VceV1`.
- The daemon implements `driver_graphics::GraphicsAdapter` (KMS via DCE6 +
  `driver_ioctl` for the amdgpu uAPI).
- Display: port legacy **`dce_v6_0.c`** + `atombios_crtc.c`,
  `atombios_encoders.c`, `atombios_dp.c`, `amdgpu_connectors.c`,
  `amdgpu_display.c`, not the DC (`display/dc`) stack Linux uses today:
  far smaller, same hardware.

## 5. Milestone ladder (SI / Pitcairn)

Legend: **H** = host-testable in `amdgpu-logic`; **V** = needs VFIO/bare metal.

### M0 PCI attach, MMIO, VBIOS fetch + ATOM parse (in progress)
- Linux: `amdgpu_drv.c` (pciidlist), `amdgpu_device.c` (`amdgpu_device_init`
  up to `amdgpu_get_bios`), `amdgpu_bios.c` (`check_atom_bios`,
  `amdgpu_acpi_vfct_bios`, `amdgpu_read_bios`, `si.c: si_read_bios_from_rom`),
  `atom.c` (`amdgpu_atom_parse`, `amdgpu_atom_execute_table`),
  `amdgpu_atombios.c` (firmware info, clocks, GPIO/I2C, connector tables).
  All MIT.
- Redox: pcid-spawner `config.toml` matching class 0x03 + SI IDs; `pcid`
  handle -> map BAR2 (MMIO) and BAR0 (VRAM aperture, WC); VBIOS from
  `/scheme/acpi/tables/VFCT` (acpid exposes tables), else the ROM BAR via
  pcid config space, else `SMC`/`ROM_INDEX` read (`si_read_bios_from_rom`).
- Steps: (a) DONE: image/ROM header/master tables/table headers, VFCT parser,
  SI PCI IDs (H). (b) DONE for M0: FirmwareInfo (boot sclk/mclk, reference
  clock, pixel PLL limits), ASIC_INIT_PARAMETERS, VRAM_UsageByFirmware (sizes
  the interpreter's FB scratch), VBIOS part number / build date (H).
  GPIO_I2C / Object_Header / VRAM_Info decoders move to M1/M2 where they are
  used. (c) DONE: **ATOM bytecode interpreter** (`logic/src/atom/interp/`, a
  port of atom.c keeping AMD's MIT notice) against `trait AtomHost`
  (MM reg read/write, PLL/MC defaulting to no-ops like amdgpu's `cail_*`,
  udelay); `Interpreter::asic_init` = `amdgpu_atom_asic_init` (H).
  (d) SKELETON: `source/amdgpud` attaches through pcid, maps BAR2 (SI rmmio;
  CIK+ would be BAR5), takes the VBIOS from `/scheme/acpi/tables/VFCT-*`,
  then the expansion ROM BAR, then `--vbios <file>`/`AMDGPUD_VBIOS`, logs
  identity, runs ASIC_Init when `CONFIG_MEMSIZE` (0x150A) reads 0 or
  0xffffffff (Linux `amdgpu_device_need_post` for pre-CIK), logs VRAM size,
  then exits (V: not run yet).

M0 interpreter notes (differences from atom.c are all about untrusted input):
- All 126 opcodes of atom.c's `opcode_table` are implemented with its
  semantics (attribute byte, src/dst alignment via `atom_dst_to_src`, WS
  specials, FB scratch window, data-block IDs, `SET_PORT` + IIO methods incl.
  atom.c's read-0x7F / write-0xFF method lookup, MM register 0 write `<< 2`).
  REPEAT / SAVE_REG / RESTORE_REG are no-ops consuming no operands, exactly
  as atom.c ("unimplemented!"); PCI and SYSIO ports ignore accesses as
  atom.c does. Opcode 0 / >= 127 ends the table without error (atom.c).
- Every fetch is bounds-checked (out of image -> `ExecError::OutOfBounds`);
  atom.c's 20 s same-jump-target timer is replaced by an instruction budget
  per top-level call (default 2^26, `set_instruction_budget`); CALL_TABLE
  depth limit 32 (atom.c); shifts >= 32 give 0 (C UB); the parameter space is
  a slice whose length is enforced in dwords (Linux callers pass bytes); FB
  scratch capped at 1 MiB.
- Tests: hand-assembled tables (`logic/tests/common/asm.rs`, opcode numbers
  written down independently from atom.c) against a recording fake host;
  a seeded fuzz test over random images (3000 iterations by default,
  `ATOM_FUZZ_ITERS` for soaks; 200k iterations ran clean in release).

Still needing hardware (VFIO/bare metal) for M0:
1. Run `amdgpud` on 02:00.0 under VFIO: check pcid gives BAR2 = 256 KiB MMIO,
   the ROM BAR path (QEMU `romfile=`) or `--vbios` delivers the image, and
   ASIC_Init completes (`CONFIG_MEMSIZE` becomes 2048).
2. Bare metal: VFCT lookup by bus number (pcid's numbering vs. the
   firmware's), and that the boot GPU is reported as already posted.
3. Confirm registers past BAR2 via PCIE_INDEX/DATA (current Linux
   `amdgpu_device_rreg`) behave on SI; older amdgpu used MM_INDEX/MM_DATA.
4. Not ported yet: `si_read_bios_from_rom` (SMC ROM_INDEX/ROM_DATA) as a 4th
   VBIOS source, ATOM scratch-register setup (`amdgpu_atombios_scratch_regs_init`),
   and a recipe.toml / pcid-spawner installation of `config.toml`.

### M1 Display: DCE6 modeset of a linear framebuffer (replaces vesad on this GPU)

**Status (2026-12-12): host logic done.** `display/` holds:
- EDID parsing, CVT-RB/DMT modes and DCE6 mode validation;
- `amdgpu_pll_compute`;
- the VBIOS display data: FirmwareInfo clocks, GPIO_I2C, GPIO_Pin_LUT, Object_Header paths and routers;
- dce_v6_0 register lists: surface, page flip, line buffer, watermarks, CRTC, VGA and IRQ masks;
- HPD/IRQ decoding;
- ATOM arguments: SetCRTC_Timing/DTD, EnableCRTC, BlankCRTC, SetPixelClock v5/v6, DIG encoder v4 and transmitter v4/v5.

There are 67 tests, including seeded fuzzing. Not supported yet: spread spectrum, tiled surfaces, interlace, scaling and SelectCRTC_Source.

**M1a (2026-12-17): DisplayPort AUX, host-tested; display probe ready for hardware.**
- `display/dp/`: AUX requests through the VBIOS ProcessAuxChannelTransaction table (request at scratch byte 4, reply at byte 20), DPEncoderService GET_SINK_TYPE, DPCD access with DRM's retry rules, I2C over AUX for EDID (E-DDC segments), receiver caps / link status / link config, and the link-training state machine (`amdgpu_atombios_dp_link_train`) behind a `DpSource` trait. 36 tests against a fake sink with a link model and hand-assembled ATOM tables.
- amdgpud `m1.rs` runs after M0 on every card: logs the VBIOS display paths, senses each DP connector's HPD (enabling the pin for the read if needed), and reads DPCD caps, sink count, OUI and EDID over AUX; picks a mode and link config. It does not modeset. One line ends it: `amdgpud: M1a RESULT: PASS|FAIL|NONE (...)`. `/etc/amdgpud/stop-after` = `M1a` stops amdgpud there.
- Hardware: the monitor is on 06:00.0 (the boot VGA, all six DP outputs). `config/x86_64/amdgpu-display-test.toml` (stops after M1a) and `tools/vfio-gpu-display-test.sh --take-host-display` (needs the desktop stopped, run over SSH; gives 06:00.0/06:00.1 back to amdgpu after).

- Hardware run 1 (2026-12-17): FAIL. Path 3 (DP-4, HPD 4) sensed the monitor, but the first DPCD read gave "AUX flags not zero". The VBIOS table returns that for any AUX_SW_STATUS error flag, a plain RX_TIMEOUT included, so the cause is not known. Changed for run 2:
  - the `dce_v6_0_hw_init` pieces Linux runs before any AUX now come first (`display/modeset/init.rs`: VGA renderer off, INIT for every DP transmitter, display engine clock). Skipped when the firmware posted the card, except on the display test images;
  - each distinct AUX failure is logged with raw AUX_SW_STATUS (decoded), AUX_CONTROL, AUX_SW_CONTROL and the pad register;
  - the first DPCD read is tried for 10 rounds, 100 ms apart, for a monitor leaving deep sleep.

- Hardware run 2 (2026-12-17): FAIL, cause found. The init steps ran (six transmitter INITs, display clock 625 MHz). Path 3 failed all 320 reads with AUX_SW_STATUS 0x801 (NON_AUX_MODE), and DPEncoderService reports sink type 4 (DVI), not 19: the monitor (LG HDR 4K) is on HDMI through a passive DP++ adapter. The user has no DisplayPort cable (2026-12-17), so HDMI is the path to make work. Empty connectors answer 0x201 (HPD_DISCON).
- For run 3: a sink whose type is not DisplayPort/eDP is read over DDC. `display/ddc/` is `amdgpu_i2c.c`'s GPIO pin handling, a bit-banged I2C master (10 us, 2.2 ms stretch timeout) and the E-DDC block read with re-reads; `display/cea.rs` finds the HDMI vendor block. `m1_ddc.rs` logs the EDID, HDMI or DVI, the TMDS limit and the mode. 10 host tests against a simulated I2C bus; 653 pass. PASS now also counts sinks read over DDC.
- Hardware run 3 (2026-12-17): PASS. Path 3 read over DDC in about 0.1 s: GSM 774f "LG HDR 4K", EDID 1.3 with its CEA block, HDMI, max TMDS 300 MHz.

**M1b (2026-12-17): modeset of one DP output, host-tested; ready for hardware.**
- `display/modeset/`: the DCE6 modeset of one CRTC and one UNIPHY DIG in DRM helper order (hw_init pieces: VGA render off, transmitter INIT, display engine clock; mode_fixup: AdjustDisplayPll; encoder prepare: SelectCRTC_Source, FMT; CRTC prepare: power gating, lock, DPMS off; CRTC mode_set: SetPixelClock with computed dividers, SetCRTC_UsingDTDTiming, scanout surface, overscan/scaler off, cursor off, line buffer with the DMIF poll, watermarks; encoder mode_set: video off, sink D3, transmitter off; CRTC commit: enable, unblank, identity LUT, unlock; encoder commit: DIG SETUP + panel mode, transmitter ENABLE, `link_train_with` through the DIG tables, DP video on). Hardware behind a `DisplayHw` trait; `AtomDisplayHw` runs it over the interpreter. `atom_args/output.rs` (AdjustDisplayPll 1.1-1.3, SelectCRTC_Source 1.2/1.3, overscan, scaler, display engine clock), `pipe.rs` (LUT, cursor, FMT, interleave), `test_pattern.rs`. 15 tests against a recording fake with the DP sink model.
- amdgpud `m1b.rs`: only when `/etc/amdgpud/stop-after` = `M1b`. Draws the test pattern at VRAM offset 16 MiB through BAR0 (MC address from HDP_NONSURFACE_BASE, checked against MC_VM_FB_LOCATION), modesets the first monitor M1a read on CRTC 0, then checks the link status and that the CRTC frame counter moves. Logs each step; ends with `amdgpud: M1b RESULT: PASS|FAIL (...)`. No M2: the MC stays as POST left it.
- Hardware: `config/x86_64/amdgpu-display-m1b.toml`, `tools/vfio-gpu-display-test.sh --take-host-display --stage M1b` (keeps the VM up HOLD=30 s after the result so the monitor can be checked). Not done: spread spectrum, the paired CRTC's line buffer share, audio, eDP panel power.

**M1b over TMDS (2026-12-17): PASS on hardware, first run.** The monitor showed the colour bars at 1920x1080@60 (user, 2026-12-17); every step ran, PPLL2 locked, the CRTC counted 6 frames in 0.1 s.
- `seq::Output` is `Dp { caps, link }` or `Tmds`. TMDS runs the same sequence in encoder mode DVI on PPLL2 (`dce_v6_0_pick_pll`), without DP video off/on, the sink power write and link training, as `amdgpu_atombios_encoder_setup_dig` does. DVI signalling needs no infoframes; a clock over 165 MHz is refused.
- M1a hands M1b the sink it read over DDC. Its mode is the largest progressive detailed timing in the base block or the CEA extension (`cea::detailed_modes`) under 165 MHz: 1920x1080@60 CVT-RB (138.5 MHz) on this monitor.
- Replayed on the Mac Pro's VBIOS with fake registers: every table revision is supported (transmitter 1.5, DIG encoder 1.4, SetPixelClock 1.6, AdjustDisplayPll 1.3, SelectCRTC_Source 1.2) and the sequence completes once PPLL0 (0x1707) and PPLL2 (0x1727) report lock.
- Not done: CEA short video descriptors (VICs); HDMI audio.

**HDMI mode for 3840x2160@30 (2026-12-17): PASS on hardware, first run.** The monitor showed the colour bars at 4K (user, 2026-12-17); 24 steps ran, PPLL2 locked at 297 MHz, the CRTC counted 3 frames in 0.1 s.
- `Output::Tmds { hdmi }`: an HDMI sink (HDMI vendor block in its EDID) gets encoder mode HDMI and clocks to 297 MHz (`amdgpu_max_hdmi_pixel_clock` before Tonga), still one link of 4 lanes; a DVI sink keeps DVI signalling to 165 MHz.
- `display::hdmi` + the "HDMI packets" step (after the encoder's DPMS off, where Linux calls `dce_v6_0_afmt_setmode`): AV mute, null and general control packets, the AVI infoframe, send and repeat on line 2. The DIG's AFMT block sits at the CRTC offsets (DIG 5: +0x2F00).
- AVI infoframe: RGB, VIC 0, as Linux sends for 4K@30 on this hardware (it keeps the HDMI 1.4 4K code for a vendor infoframe that dce_v6_0.c never sends). VIC 0 also means full-range RGB to the sink, which is what the CRTC outputs.
- No audio: no ACR, DTO, audio infoframe or sample packets.
- M1a now picks 3840x2160@30 (297 MHz, from the CEA block) on the Mac Pro's monitor.
- Replayed on the Mac Pro's VBIOS: all tables take mode HDMI at 29700 x10 kHz; PLL dividers fb 88, ref 2, post 4.
- Hardware: `tools/vfio-gpu-display-test.sh --take-host-display --stage M1b`, started with systemd-run (a terminal dies with the desktop).

**M1c1: amdgpud as the system display (2026-12-18): PASS on hardware.**
- driver-graphics has no page-flip or atomic ioctl: clients use SETCRTC, SETPLANE and DIRTYFB. `kms.rs`: one CRTC with a primary plane, a connector per DisplayPort path (DP-1..6) carrying what the M1a probe read (status, EDID blob, modes from `display::kms::sink_modes`, the default first).
- SETCRTC only records the mode; the modeset runs when the first framebuffer reaches the plane (the sequence needs a surface). After that `display::kms::plane_action` picks: same buffer nothing (DIRTYFB: scanout reads VRAM), same layout a flip the CRTC takes at vblank (`page_flip_writes`), else `set_base_writes`.
- Dumb buffers are VRAM BOs (`dumb_layout`: 64-pixel pitch, as `amdgpu_mode_dumb_create`), mapped through BAR0, shadowed by the client. A framebuffer must be a linear 32-bit VRAM BO.
- amdgpud registers with inputd as a display when the probe found a monitor (else render only, as before): the console moves over from vesad.
- The modeset now runs after M2-M5 (GMC, GART, rings up), not on the VBIOS's memory setup as M1b did.
- Not done (M1c2): hotplug (connectors keep the probe at start), output off (SETCRTC without a mode leaves the last frame), tiled scanout, cursor, gamma. DP sinks: only the base EDID block is read over AUX.
- Hardware: `tools/vfio-gpu-display-test.sh --take-host-display --stage M1c` (image `amdgpu-display-m1c`): expect "M1c RESULT: PASS" and Redox's text console on the monitor.
- Result (06:00.0, two runs): "M1c RESULT: PASS (3840x2160@30 on DIG 5 over single-link TMDS (HDMI mode, AVI infoframe), ... scanning out a client framebuffer)"; fbcond handed over from vesad and the login console was seen on the monitor at 4K.
- Host finding: QEMU's bus reset at VM start made pciehp on the slot's port (0000:00:03.0) report "Link Down" and mark the card inaccessible; the guest's MSI enable was then lost and M3 dma-trap saw no interrupt. The test script now unbinds pciehp from that port for the run and rebinds it at hand-back; with that the interrupts arrive and the card no longer drops off the bus at hand-back. `tools/vfio-gpu-test.sh` does not do this yet.
- Open: "M4c cp-load: step 2 timed out" warning (run 2) and GB_ADDR_CONFIG reading back 0x10000000; neither stopped the run. Look at both in M1c2.

Next:

**M1c2a: tiled scanout and the hardware cursor (2026-12-18): PASS on hardware.**

What cosmic-comp's Redox backend asks of its display: one GBM scanout BO (radeonsi: 2D tiled) added with ADDFB and shown with SETCRTC, DIRTYFB per frame, and a 64x64 dumb buffer on the cursor plane (MODE_CURSOR2).
- logic `display/tiling.rs`: a BO's tiling flags to the GRPH_CONTROL tiling fields (linear, 1D thin, 2D thin; other array modes refused), in `Surface` and `set_base_writes`; a change of tiling is a set-base, not a flip. `display/cursor.rs`: show/move/hide writes of `dce_v6_0_crtc_cursor_set2`. Tests: `tests/display_plane.rs`.
- amdgpud: `kms.rs` takes tiled framebuffers; `cursor.rs` and a cursor plane on the CRTC (`cursor_size` 64x64); the cursor is put back after a modeset.
- Hardware: `tools/vfio-gpu-display-test.sh --take-host-display --stage M1c2` (image `amdgpu-display-m1c2`): `amdgpu-info --kms` shows a 1D-tiled picture it filled through the CPU (colour bars, white frame, white diagonal) and sweeps a cursor down the diagonal for 25 s. Expect "M1c2 scanout: tiled framebuffer", "M1c2 cursor:" and "[amdgpu-info] M1c2 RESULT: PASS". 2D tiling is only exercised by radeonsi (the cosmic-amdgpu image; Mesa and LLVM are built in the main tree only).
- Result (06:00.0): "M1c2 scanout: tiled framebuffer 3840x2160 pitch 15360 ..., GRPH_CONTROL tiling bits 0x04200000 (SetBase)", 1538 cursor moves, "M1c2 RESULT: PASS (0 check(s) failed)"; bars, frame, diagonal and cursor seen clean on the monitor. 1D tiling only.

**M1c2b: hotplug, blanking, gamma (2026-12-18): PASS on hardware.**

- Hotplug: every DP connector's HPD pin is armed as `dce_v6_0_hpd_init` does (logic `hpd_arm_writes`); an HPD IV is acked and re-armed in `Device::service`, and the serving loop then rescans (`kms_hotplug.rs`): a monitor that appeared is probed as at start (`m1::probe_one`) and its connector filled, one that left is disconnected; clients get `notify_connector_hotplug`. The CRTC keeps running; a DP sink that returns gets a modeset (link training), untested without a DP cable. A card that starts with no monitor stays render-only.
- Output off: SETCRTC without a mode, or the primary plane without a framebuffer, blanks the CRTC (BlankCRTC, logic `modeset/blank.rs`); timing and link stay up and the next framebuffer unblanks without a modeset. Not the full DPMS off (CRTC and transmitter off, monitor asleep).
- Gamma: MODE_SETGAMMA's ramp is written to the LUT (logic `gamma_lut_writes`, `gamma_from_blob`) and kept across modesets.
- Hardware: stage M1c2 again; `amdgpu-info --kms 2 10 25` now adds 3 s of inverted colours, 25 s to pull the cable and put it back, and RMFB (black screen). Expect "M1c2 hotplug: DP-4: disconnected" / "connected", "M1c2 gamma:", "M1c2 output: blanked".
- Result (06:00.0): "M1c2 gamma: a client's ramp" twice with the inverted colours seen, "M1c2 output: blanked (BlankCRTC)" with the black screen seen, and with the cable pulled "M1c2 hotplug: DP-4: disconnected" then, 4 s later, the EDID read again and "DP-4: connected, 6 mode(s)": the HPD interrupt arrives on this card.
- The unplug made fbcond and fbbootlogd panic (console-draw rebuilt its display list to nothing and unwrapped): `recipes/core/base/redox-console-hotplug.patch` keeps the console when no monitor is left. Built into the image; not yet run with a cable pull.

**M1c3: COSMIC on amdgpud (2026-12-18): the desktop is on the monitor.**

Branch `amdgpu` is merged into `cosmic-wayland` (the COSMIC, Mesa and LLVM builds are there). Image `cosmic-amdgpu`; `tools/vfio-gpu-display-test.sh --take-host-display --stage cosmic` (4 CPUs, 8 GiB; ends 90 s after the compositor's buffer is scanned out; the compositor's log is copied to the serial console as "[wayland.log]").
- cosmic-comp's Redox backend finds the EGL device of `display.amdgpu`, renders with radeonsi ("AMD Radeon R9 200 Series (radeonsi, pitcairn, ...)") into its GBM scanout BO (2D tiled, tile mode 12: tiling flags 0x6006a4) and amdgpud scans it out at 3840x2160 with the pointer on the cursor plane. Wallpaper, panel and dock seen, 1 to 15 ms a frame.
- Fix, VRAM alignment: `GEM_CREATE`'s alignment was ignored (BOs were page aligned). A 2D-tiled surface whose base is not on addrlib's base alignment is scanned out scrambled at pixel level, because the CRTC reads it at its physical address while the GPU wrote it through an aligned VA (the scanout BO was at MC 0xf408f0c000; now 0xf409000000). 1D-tiled and linear scanout do not care, which is why M1c2a passed. `McSetup::alloc_visible_aligned`, used for every GEM BO in VRAM.
- Fix, big system-memory BOs: a GTT BO is contiguous pages here and the kernel hands out at most 4 MiB (order 10), so the wallpaper's 33 MiB upload failed ("Failed to allocate a buffer", blank background). Such a BO now goes to CPU-visible VRAM ("system-memory BO placed in VRAM"). A stopgap: 256 MiB is visible. GTT BOs of scattered pages are the fix.
- Not a fault: GB_ADDR_CONFIG reads 0x10000000 and DMIF_ADDR_CALC 0x10000000, DMIF_ADDR_CONFIG 0x10011003 after 0x12011003 is written. Linux's amdgpu on this card reads the same (debugfs `amdgpu_regs`), and its GB_TILE_MODE table matches ours.
- Wayland clients render on the GPU too (linux-dmabuf; the panel, dock and applets are wgpu GLES clients). Two faults on the way:
  - Applets died in `eglMakeCurrent` -> `driUnbindContext` -> `st_glFlush` -> `tc_flush` -> radeonsi's flush, calling `amdgpu_cs_sync_flush` in an unmapped library. Mesa's DRI megadriver is one file with several names (`swrast_dri.so`, `radeonsi_dri.so`); relibc maps it once per name and looks symbols up in the global scope first. wgpu makes a software display first (copy one), then a display for its Wayland window (copy two, radeonsi), whose call to the exported `amdgpu_winsys_create` reached copy one: its winsys was copy one's code, and copy one is dlclosed with the first display. `recipes/libs/mesa/redox-dri-local-winsys.patch` keeps `amdgpu_winsys_create`, `radeon_drm_winsys_create` and `ac_init_shared_llvm_once` local to the megadriver (upstream exports them for the video drivers, not built here). The fix for relibc, not done: one object for a file opened by several names, and no unmapping of an object another one is bound to.
  - Dark icons: each client's 32 MiB VRAM BO was refused ("GEM_CREATE ... in domains 0x4: no memory"). Every VRAM BO came from the 256 MiB behind BAR0. A `NO_CPU_ACCESS` BO (radeonsi's tiled textures and render targets, the scanout BO) now comes from the whole 2 GiB, top down (`McSetup::alloc_hidden_aligned`), has no CPU mapping (GEM_MMAP: EPERM) and is not cleared (Linux clears with the GPU; to do).
  - Result: no allocation failures, no applet crashes, icons right, up to 114 frames in 5 s.
- Open: no keyboard or mouse in the guest (the host's are not passed through); `COSMIC_COMP_READBACK=1` (linear scanout of a read-back frame) takes 14 s a frame at 4K, reading VRAM through BAR0; `pop-launcher` segfaults once at start.

- Keyboard and mouse in the VFIO guest; GTT BOs of scattered pages; clearing NO_CPU_ACCESS VRAM with the GPU; relibc: one object per file; full DPMS off; the M4c cp-load timeout warning;
- check table revisions, PPLL limits, HPD GPIOs and watermark registers on the Mac Pro.
- Linux: `dce_v6_0.c` (crtc/encoder/connector/plane, `dce_v6_0_crtc_do_set_base`),
  `atombios_crtc.c` (SetPixelClock, EnableCRTC, SetCRTC_Timing),
  `atombios_encoders.c`, `atombios_dp.c` (DP link training), `amdgpu_i2c.c`
  + `amdgpu_connectors.c` (DDC/EDID, HPD), `amdgpu_display.c`. MIT.
- Redox: `GraphicsAdapter` (connectors/CRTCs/planes, dumb buffers in VRAM
  through BAR0), hotplug events, cursor via DCE cursor regs.
- Tests: EDID parser, DP link-training state machine, PLL divider
  computation (`amdgpu_pll_compute`), mode-to-CRTC timing (H). Scanout (V).
  NOTE risk R1: the VFIO GPU has no monitor wired.

### M2 Memory: GMC v6, GART, VM, VRAM manager, GEM BOs
- Linux: `gmc_v6_0.c` (MC init, `gmc_v6_0_mc_load_microcode` with `*_mc.bin`,
  VM contexts 0..15, `gmc_v6_0_gart_enable`), `amdgpu_gart.c`,
  `amdgpu_vm.c`/`amdgpu_vm_pt.c`/`amdgpu_vm_cpu.c` (2-level page tables on
  SI, PDE/PTE format, `amdgpu_vm_bo_update`), `amdgpu_vram_mgr.c`,
  `amdgpu_object.c`, `amdgpu_gem.c`. MIT (vm_pt: GPL-2.0 OR MIT).
- Redox: GTT pages from `common::sgl`/`dma` (scatter-gather, like virtio-gpud);
  VRAM sub-allocator in the daemon; client mmap through `mmap_prep`.
- Tests: VRAM allocator (buddy/range, alignment, fragmentation), GART/PTE
  encoding, VA range validation for `GEM_VA`, MC firmware header parsing (H).
  GART + VM page-walk on hardware via CPU-written PTEs and a DMA copy (V).

M2 host-testable part (done, `logic/src/{mem,gmc,vm,gem.rs}`):
- `mem::RangeAllocator`: one page-granular allocator for VRAM and the GART
  aperture (contiguous or scattered, power-of-two alignment, bottom-up or
  top-down, `limit_pages` = TTM `lpfn` for CPU-visible placement, exact
  reservations, merge on free, used / visible-used / reserved counters).
  **Design: interval free list** (sorted `BTreeMap` of free extents, first
  fit, last fit for top-down) rather than drm_buddy. Reasons: reservations
  at arbitrary offsets (stolen VGA, 9 MiB + a viewport-sized tail) and the
  GTT's drm_mm-style use need exact ranges, which a buddy splits into many
  blocks; contiguous requests need no power-of-two rounding (a buddy wastes up
  to half); live BOs number in the thousands, so O(free extents) first fit is
  cheap; and the invariants (no overlap, counters = extents) are simple
  enough to fuzz. Cost: worse fragmentation behaviour than a buddy under
  long random churn; revisit if `largest_free_pages` shows it on hardware.
  Scattered requests take aligned pieces from successive holes and are
  all-or-nothing.
- `mem::vram`: `gmc_v6_0_get_vbios_fb_size`, `amdgpu_gmc_init_vga_resv_regions`
  (split at 9 MiB, nothing if < 8 MiB would be left) and the SR-IOV-only
  `VRAM_UsageByFirmware` reservation (plain usage only sizes ATOM scratch).
- `gmc::mc_layout` / `vm_config`: VRAM at `(FB_LOCATION & 0xFFFF) << 24`,
  GART placed LOW (gart_location), AGP disabled, 40-bit mc_mask; VM size from
  RAM x3 (64 GiB RAM -> 256 GB, PD + PT, block size 10, fragment 9: matches
  the Mac Pro's dmesg). `gmc::program`: `gmc_v6_0_mc_program` and
  `gmc_v6_0_gart_enable` as `RegWrite` lists, values checked against hand
  computation.
- `vm`: PTE/PDE encode/decode (SI drops EXECUTABLE/PRT, 40-bit 4 KiB
  addresses, unknown bits rejected), `bo_pte_flags` / `mapping_pte_flags`,
  `VmLayout` (PD/PT sizes), `PageTables` (reports missing PTs, `add_pt`
  returns the PDE write, `map`/`unmap` return PTE runs like
  `update(pe, addr, count, incr, flags)`, fragments per
  `amdgpu_vm_pte_fragment`), `walk` for round-trip tests.
- `gem::validate_create`: GEM_CREATE flags/domains/TMZ/GDS checks, page
  rounding, `amdgpu_bo_validate_size`, errno mapping.
- Deviations from Linux (all stricter): zero-size BOs, non-power-of-two or
  > 1 GiB alignments, overflowing sizes are rejected; fragments are also
  limited by the physical alignment (Linux trusts VA alignment); a pre-OS FB
  larger than VRAM reserves nothing (Linux's u64 subtraction wraps).

Still needing hardware for M2:
1. Read MC_VM_FB_LOCATION / CONFIG_MEMSIZE / D1VGA_CONTROL / VIEWPORT_SIZE
   under VFIO and on bare metal; check `mc_layout` gives VRAM at
   0xF400000000 and the stolen reservation matches the GOP mode.
2. Replay `mc_program_writes` + MC firmware load + `gart_enable_writes`,
   then a DMA copy through a GART mapping and through a VM (VMID 1) mapping
   built by `PageTables` (CPU-written PTEs).
3. Verify (flagged): PTEs for VRAM hold the **VRAM offset**
   (`vram_base_offset` = 0 on dGPUs) while PDEs and the page-table base
   registers hold **MC addresses** (`amdgpu_bo_gpu_offset`); the fragment
   field with the L2 BIGK settings; the unnamed `0xA << 7` in
   MC_VM_MX_L1_TLB_CNTL and registers 0x575..0x577; that
   VM_CONTEXT1_PAGE_TABLE_END_ADDR = max_pfn - 1 with block size 10.
4. Not done: GEM_VA / VM ioctl validation, BO eviction, a DMA copy through
   the GART / a VM (needs M4's DMA ring), VM fault interrupts (M3).

M2 bring-up in amdgpud (`amdgpud/src/m2.rs`, after M0's POST; pure parts in
`logic/src/{ucode.rs,step.rs,gmc/{setup,hw_init,mc_ucode}.rs,mem/vram_test.rs}`):
- `step::RegStep` (write, read-modify-write, posting read, poll with a
  timeout that warns or fails) and `step::run_steps`, the one executor; the
  daemon only implements `RegIo` (MMIO + udelay). Polls are Linux's
  `usec_timeout` loops (100000 reads, 1 us apart).
- `ucode::McFirmware`: `common_firmware_header` + `mc_firmware_header_v1_0`
  (amdgpu_ucode.h), `size_bytes == file size` (amdgpu_ucode_validate), and,
  stricter than Linux: version 1.0 only, arrays inside the file and after the
  header, whole dwords / whole io_debug pairs, non-empty ucode. Both real
  files (pitcairn_mc.bin v0xa47500: 36 pairs, 7775 dwords; si58_mc.bin
  v0xa77850: 36 pairs, 7986 dwords) parse (checked once, not in the tests).
- `gmc::mc_ucode`: `mc_firmware_name` (`si58_mc.bin` when
  MC_SEQ_MISC0[31:24] == 0x58, any chip) and `mc_load_steps` =
  `gmc_v6_0_mc_load_microcode` (None if MC_SEQ_SUP_CNTL.RUN is set).
- `gmc::setup::mc_setup`: layout from FB_LOCATION / CONFIG_MEMSIZE / BAR0,
  GART 1 GiB (Hainan 256 MiB), pre-OS reservations (`keep_stolen` = Apple
  subsystem vendor and VRAM at MC 0), scratch page; `alloc_gart_table`
  (8 bytes per GPU page: 2 MiB, contiguous, CPU-visible). VM size uses
  `vm_config(0)` (64 GiB minimum; RAM size is not read yet).
- `gmc::hw_init`: `mc_program_steps` (HDP init, idle wait, VGA lock-out
  RMWs when the chip has a display, apertures, idle wait, then
  `BIF_FB_EN = READ|WRITE`, which SI does in gfx_v6_0_constants_init and
  gmc_v7 right after the apertures), `hdp_flush_steps` (si_flush_hdp),
  `readback_checks`, fault status/address registers.
- `mem::vram_test`: 64 probe pages spread over the free part of the visible
  window (never a reservation, the scratch page or later the GART table),
  4 patterns (0x55.., 0xAA.., walking ones, address ^ salt); every page of a
  pass is written before any is read, so aliasing shows.

Sequence (`amdgpud: M2 step <name>: ok`, or `...: FAILED: <reason>` at
ERROR level, then exit(1) without the remaining steps):

| Step | What | Linux |
| --- | --- | --- |
| `mc-setup` | read FB_LOCATION, CONFIG_MEMSIZE, D1VGA_CONTROL, VIEWPORT_SIZE, PCI subsystem vendor; layout, reservations, scratch page; log HDP_NONSURFACE_BASE vs VRAM base >> 8 | gmc_v6_0_mc_init, amdgpu_gmc_get_vbios_allocations, mem_scratch_init |
| `mc-firmware` | MC_SEQ_MISC0 -> file, read `/usr/lib/firmware/amdgpu/<file>` (<= 1 MiB), parse. Missing/bad: warning if the sequencer runs, else FAILED | gmc_v6_0_init_microcode |
| `mc-program` | mc_program_steps (idle waits only warn, as Linux) | gmc_v6_0_mc_program (+ BIF_FB_EN) |
| `mc-ucode` | upload unless MC_SEQ_SUP_CNTL.RUN; TRAIN_DONE D0/D1 waits warn; afterwards RUN must read 1 | gmc_v6_0_mc_load_microcode |
| `mc-idle` | SRBM_STATUS MC busy bits clear within 100 ms, else FAILED | gmc_v6_0_wait_for_idle |
| `vram-map` | map BAR0 write-combined (pcid passes WC to physmap); must cover visible VRAM | amdgpu_bo_init / aper_base |
| `vram-test` | 64 pages x 4 patterns through BAR0, mismatch -> FAILED with offset, written and read value | (none; emu-mode amdgpu_gmc_vram_checking is the closest) |
| `gart-table` | allocate 2 MiB in visible VRAM, zero it through BAR0, check one dword per page, HDP flush | gmc_v6_0_gart_init, amdgpu_gart_table_vram_alloc |
| `gart-enable` | dummy page = one `common::dma` page; gart_enable_writes | gmc_v6_0_gart_enable |
| `vm-check` | VM_CONTEXT0/1_PROTECTION_FAULT_STATUS == 0; L1 TLB, L2 CNTL/CNTL3, CONTEXT0 base, CONTEXT0/1 CNTL read back as written | (checks only) |

Then `amdgpud: M0+M2 complete, exiting` (tools/vfio-gpu-test.sh stops on
that line, on `ERROR].*amdgpud`, or on a panic). Order note: Linux runs
mc_program before the microcode upload (hw_init), and so does amdgpud; the
extra fatal `mc-idle` comes after the upload.

What the next VFIO run verifies, in order: (1) M0 as before (BAR2, VBIOS
from the ROM BAR, ASIC_Init, CONFIG_MEMSIZE 2048); (2) FB_LOCATION gives
VRAM at 0xF400000000 and HDP_NONSURFACE_BASE matches it; (3) MC_SEQ_MISC0
memory type (expect 0x5 = GDDR5 in bits 31:28) and which MC file applies;
(4) whether ASIC_Init left the MC sequencer running (then no upload, as on
Linux) or the upload runs and trains (TRAIN_DONE warnings show if not);
(5) MC idle; (6) BAR0 can be mapped WC and 64 pages read back all four
patterns; (7) the 2 MiB GART table clears; (8) gart_enable's registers read
back and no protection fault is latched. Not verified yet: any GPU access
through the GART/VM (needs a DMA or GFX ring, M4).

### M3 IH interrupts and fences
- Linux: `si_ih.c` (IH ring, `si_ih_decode_iv`), `amdgpu_ih.c`,
  `amdgpu_irq.c` (src_id dispatch), `amdgpu_fence.c` (seqno in writeback,
  `amdgpu_fence_process`). MIT.
- Redox: MSI via pcid, `/scheme/irq`, event loop; writeback page in DMA memory.
- Tests: IV decoding, ring wrap/rptr/wptr math, fence seqno wraparound (H).
  Real IRQ delivery and the SRBM soft reset path (V).

M3 host-testable part (done, `logic/src/{ih,fence.rs}`):
- `ih`: `decode_iv` (src_id 7:0, src_data 27:0, ring_id, vmid; no PASID on
  SI), `classify` for CRTC vblank/vline 1..6, page flip 8..18, HPD 42,
  VM fault 146/147, CP EOP 181 (ring 0 gfx, 1/2 compute), CP privileged
  register 184 / instruction 185, DMA trap 224/244. `IhRing`: wptr overflow
  bit handling as `si_ih_get_wptr` (rptr = wptr + 16, then the
  OVERFLOW_CLEAR set/clear writes), wrap, `drain` with a per-pass limit,
  `irq_init_writes` = `si_ih_irq_init`. Deviation: wptr is masked to whole
  16-byte entries and the ring memory length is checked, so a hostile
  writeback value cannot make the decoder read past the ring (Linux indexes
  `ring[rptr/4 + 3]` unchecked).
- `fence::FenceRing`: emit/process/is_signaled across the 32-bit wrap,
  force_completion, `RingFull` instead of waiting, read-back values outside
  `last_seq ..= sync_seq` rejected (Linux trusts them), timeouts as ticks
  without progress.
- Fuzz: `ih_fuzz` (random ring sizes, contents, lengths and raw wptrs incl.
  the overflow bit) and a fence invariant test; soak in release: 200k
  iterations, 35M entries decoded, no panic.

M3 bring-up in amdgpud (`amdgpud/src/{m3.rs,m3/dma.rs,m3/hpd.rs,irq.rs}`,
after M2; pure parts in `logic/src/{gmc/gart.rs,sdma/,ih/selftest.rs}` and
`ih::disable_writes`). The test interrupt comes from DMA engine 0: the SI
async DMA engine needs no firmware, so its ring works before M4, and a
FENCE + TRAP tests the fence path too. Run 1 (2026-12-13) used HPD pin 0
instead and got nothing: INT_STATUS and DISP_INTERRUPT_STATUS stayed 0
with either polarity on a pin that reads "not connected" (this D300 drives
no display). The pin is now only probed, not required.

| Step | What | Linux |
| --- | --- | --- |
| `irq-vector` | MSI (else INTx) from pcid; a thread waits on an event queue for the IRQ handle (a read of `/scheme/irq` does not block: 0 bytes = nothing pending) and passes each interrupt on | amdgpu_irq_init (pci_enable_msi) |
| `gart-map` | 64 KiB IH ring, a writeback page and a 4 KiB DMA ring in DMA memory (WB-cached, physically contiguous) at GART pages 0..16 / 16 / 17 with VALID, SYSTEM, SNOOPED, R, W; entries written and read back through BAR0, HDP flush, VMID 0 TLB flush | si_ih_sw_init, amdgpu_ring_init (rings in GTT), amdgpu_gart_map |
| `ih-enable` | `irq_init_writes` (RPTR_REARM with MSI), read back IH_RB_CNTL/IH_CNTL enabled | si_ih_irq_init |
| `ih-quiet` | listen 100 ms before triggering anything; log interrupts and IVs (run 1: 1 interrupt, 0 IVs) | (diagnostic) |
| `dma-start` | `si_dma_start` on engine 0 with TRAP_ENABLE; rptr writeback in the writeback page; read back RB_CNTL enabled, TRAP_ENABLE, RB_BASE | si_dma_start, si_dma_set_trap_irq_state |
| `dma-write` | one WRITE packet of 0xDEADBEEF to the writeback page, poll 500 ms: proves the engine fetches its ring through the GART before a trap is blamed | si_dma_ring_test_ring |
| `dma-trap` | ack stale interrupts; FENCE (seq 0xA3D00001) + TRAP, NOP-padded to 16 dwords; need the fence value, an IV src 224 and a delivered interrupt; `FenceRing::process` | si_dma_ring_emit_fence, si_dma_process_trap_irq, amdgpu_fence_process |
| `ih-ack` | EOI; no further trap IV for 200 ms | amdgpu_irq_dispatch |
| `dma-fences` | three FENCE + TRAP in one submission: 3 trap IVs, at least one interrupt, the last seq, engine idle | amdgpu_fence_process |
| `hpd-probe` | not pass/fail: fire HPD pin 0 with each polarity, log the result, restore the pin | dce_v6_0_hpd_irq |
| `dma-stop`, `ih-disable` | stop the engine (until DMA_IDLE) and the IH (until RB_ENABLE clears) before the memory is freed | si_dma_stop, si_ih_hw_fini |

Run 2 on hardware (2026-12-13, VFIO): all steps ok. Findings:
- The trap IV's src_data is the ring dword just past the TRAP packet
  (0x15 for a TRAP at dword 0x14; 0x25, 0x2a, 0x2f for three in a row).
- Three traps in one submission gave three IVs but one MSI (RPTR_REARM
  coalesces), so the handler must drain the whole ring per interrupt.
- The first WRITE landed after 6.2 ms and the trap's MSI arrived after
  12.2 ms: probably the daemon's poll/sleep and Redox scheduling, not the
  GPU; measure before relying on latency.
- `ih-quiet` again saw 1 interrupt and 0 IVs right after the IH was enabled.
- HPD pin 0 stayed silent with both polarities, as in run 1.

Then `amdgpud: M0+M2+M3 complete, exiting`. A failed step stops the DMA
engine and the IH first; if either will not stop, or a panic happens, the
daemon logs an error and parks instead of exiting, so the GPU never writes
into freed memory. Still open after this: unmapping the GART entries after
M3 (they keep pointing at freed pages until a later milestone remaps
them), an IH quiescence check beyond RB_ENABLE, the IH_CNTL credit values
under load, overflow on hardware, and RPTR_REARM with more than one
interrupt in flight.

### M4 Firmware, GFX + DMA rings, IB submission
- Linux: `amdgpu_ucode.c` (`amdgpu_ucode_validate`, header v1), `gfx_v6_0.c`
  (`gfx_v6_0_cp_gfx_load_microcode`, `gfx_v6_0_rlc_resume`, `gfx_v6_0_ring_*`
  PM4 emitters, golden registers, `gfx_v6_0_constants_init` tiling setup),
  `si_dma.c` (DMA ring, `si_dma_ring_emit_ib`, copy/fill packets),
  `amdgpu_ring.c`, `amdgpu_ib.c`. MIT.
- Tests: firmware header validation (size/offset/CRC fields as untrusted),
  PM4 type-3 and SI DMA packet encoders, golden-register tables (H). Ring
  test (`SCRATCH_REG0` write) and IB test (V).

Split into three hardware runs, cheapest first:

**M4a DMA engine jobs (no firmware).** Runs on what M3 leaves running
(`m3::run` returns the IH, DMA engine 0, fences and their memory;
`m3::finish` stops them after M4). Pure parts in `logic/src/sdma/ib.rs`,
`gmc::setup::alloc_visible`, `gmc::hw_init::hdp_invalidate_steps`; daemon
in `amdgpud/src/m4.rs`.

| Step | What | Linux |
| --- | --- | --- |
| `dma-map` | an IB page (GART page 18), two 16 KiB system buffers (19..=22, 23..=26) and 64 KiB of CPU-visible VRAM | amdgpu_ib_get, amdgpu_bo_create |
| `dma-ib` | an IB with one WRITE to the writeback page, then fence + TRAP on the ring (5 NOPs so the IB packet ends on an 8-dword boundary) | si_dma_ring_emit_ib, si_dma_ring_test_ib |
| `dma-fill` | clear the VRAM buffer through BAR0, HDP flush, CONSTANT_FILL by IB, HDP invalidate, check every dword through BAR0 | si_dma_emit_fill_buffer, si_flush_hdp, si_invalidate_hdp |
| `dma-copy` | byte COPY system -> VRAM (checked through BAR0), then VRAM -> system (checked in memory) | si_dma_emit_copy_buffer |
| `vm-check` | no VM protection fault from the engine's accesses | gmc_v6_0_process_interrupt |

Then `amdgpud: M0+M2+M3+M4a complete, exiting`.

Hardware run (2026-12-13, VFIO): all steps ok. The IB wrote its value;
64 KiB of VRAM filled with 0 bad dwords; 16 KiB system -> VRAM -> system
with 0 bad dwords both ways; no VM fault. The VRAM -> system copy reported
126 us while the other jobs took 3-6 ms, so the millisecond latencies seen
since M3 come from the daemon's wakeup after the interrupt, not the GPU.
This also closes M2's open item of a DMA copy through the GART.

**M4b GFX firmware (host only, done).** Add `pitcairn_{pfp,me,ce,rlc}.bin` to the
recipe (same pinned linux-firmware commit, SHA-256 checked; `me` and `ce`
are symlinks to the hainan files there). Parse `gfx_firmware_header_v1_0`
(ucode_feature_version, jt_offset, jt_size) and `rlc_firmware_header_v1_0`
in `ucode.rs` with the MC parser's strictness, with tests on the real
blobs' headers and on corrupted ones.

**M4c GFX engine.** In Linux order (`gfx_v6_0_hw_init`): golden registers
(`si_init_golden_registers`, Pitcairn tables), `gfx_v6_0_constants_init`
(GB_ADDR_CONFIG, tiling mode table, raster config), RLC stop/reset/load
ucode/start (`gfx_v6_0_rlc_resume`), CP halt + PFP/CE/ME ucode load
(`gfx_v6_0_cp_gfx_load_microcode`), CP ring 0 in GTT
(`gfx_v6_0_cp_gfx_resume`, `gfx_v6_0_cp_gfx_start` with the clear state
from `clearstate_si.h`), then ring test (SET_CONFIG_REG to SCRATCH_REG0),
IB test, and an EOP fence (src 181) through the IH. Compute rings later.

Host side (`logic/src/gfx/`, 76 tests): `golden` (32 + 6 + 94 Pitcairn
rows, applied as SI does: `(old & ~and) | or`, unmasked), `config`
(constants_init head/tail, GB_ADDR_CONFIG from MC_ARB_RAMCFG, setup_rb with
harvesting, setup_spi with Linux's cumulative-shift quirk, GRBM_GFX_INDEX),
`tiling` (32 modes, tile split from the DRAM row size), `pm4` (PACKET3,
SET_CONFIG/CONTEXT_REG, IB, EVENT_WRITE_EOP fence, the IB-test frame),
`rlc` (stop/reset/resume, ucode upload, LBPW off unless DDR3, init_pg
bases), `clearstate` (SI clear state, the CSB and the cp_gfx_start
preamble), `cp` (halt, PFP/CE/ME upload, ring 0 setup, WPTR, EOP and GUI
idle interrupt enables). Not ported: compute rings, clock gating (Linux
applies it in late_init), power gating (Pitcairn has none), big-endian bits.

Daemon (`amdgpud/src/m4c.rs`, `m4c/ring.rs`), GART pages 27..=33 (16 KiB
ring, IB, RLC save/restore and clear-state blocks), writeback dwords 256
(CP rptr) and 320 (gfx fence). Steps: gfx-firmware, gfx-map, gfx-golden,
gfx-constants, rlc-resume, cp-load, cp-start (ring 0, ME_INITIALIZE, unhalt,
the 906-dword preamble read by the CP), ring-test, ib-test (IB writes
SCRATCH_REG0, fence + EOP IV + MSI), gfx-fences (3 fences, 3 IVs), vm-check;
gfx-halt (CP halted, RLC stopped) before M3's teardown. Any failure halts
the CP and RLC first, and parks if they will not halt. Golden registers go
after the GMC is up, not before as in Linux; the GUI idle interrupt stays
off so the tests see only their own interrupts. The halt waits for GRBM_STATUS.CP_BUSY
to clear (CP_ME_CNTL only echoes the write). Review risks accepted for the
first run: compute rings RB1/RB2 are left unprogrammed (harmless after the
reset the VFIO run gives), and golden rows touching MC/HDP/DMA clock gating
and light sleep change under live GART/IH/DMA traffic (none touch VM context
0 translation).

M4c on hardware (FirePro D300 by VFIO, 2026-12-13), second run: every step
ok. 8 RBs and 5 CUs in each of the 4 SE/SH; RLC running; the CP read
ME_INITIALIZE and the 906-dword preamble in 3-6 ms; ring test 0xdeadbeef in
7 us; IB test 0xdeadbeef with fence and EOP interrupt; 3 fences, 3 EOP IVs;
no VM fault; the halt saw CP_BUSY clear. The first run failed in the daemon,
not the GPU: the RLC's GUI idle interrupt queued 8 MSIs, and the kernel
answers an ack of a superseded token with 0 bytes, which `irq.rs` took as an
error; it is now logged and ignored. RLC_STAT stays 0x7 (RLC busy), so the
GUI-idle wait in rlc_stop times out with a warning; Linux also only warns.

### M5 amdgpu uAPI for libdrm_amdgpu, radeonsi, then RADV
- Linux: `amdgpu_kms.c` (`amdgpu_info_ioctl`, `amdgpu_driver_open_kms`),
  `amdgpu_cs.c` (`amdgpu_cs_parser_init`, chunk parsing, IB scheduling,
  dependencies, syncobj in/out), `amdgpu_ctx.c`, `amdgpu_bo_list.c`,
  `amdgpu_gem.c` (create/mmap/va/op/metadata/wait_idle/userptr),
  `amdgpu_vm.c` (`amdgpu_vm_ioctl`), `amdgpu_sched.c`. MIT.
- Redox: relibc marshallers + driver-graphics syncobjs (section 2), a simple
  in-daemon scheduler (one ring per IP, FIFO) instead of drm_sched.
- Tests: decoders for every ioctl payload (sizes, alignments, flags, domain
  masks, chunk counts), INFO answer builders against golden structs, CS
  validation (IB inside a mapped VA, sizes), context/BO-list handle tables (H).
  `amdgpu_test` from libdrm tests, then `glxinfo`/`eglinfo`, `vulkaninfo`,
  piglit/deqp subsets (V).

M5 split (2026-12-13), each step tested on the VFIO GPU before the next:

**M5a Render node up, INFO.** amdgpud stays running after its self-tests
(M2-M4c) and serves `display.amdgpu` through driver-graphics with no
CRTCs (render-only; M1 adds display). It builds against this tree's
patched driver-graphics (the `driver_ioctl` hook comes from
`redox-virgl.patch`, not upstream), as a cargo `[patch]` to the base
source. VERSION answers `amdgpu` 3.x. `DRM_AMDGPU_INFO` answers
ACCEL_WORKING, DEV_INFO, HW_IP_INFO/COUNT (GFX, DMA), FW_VERSION,
VRAM_GTT, MEMORY and READ_MMR_REG (only `si_allowed_read_registers`).
Wire format (until relibc marshals it, M5c): the 32-byte `drm_amdgpu_info`
followed by `return_size` bytes the driver fills. Host: request decoders
and answer encoders against `amdgpu_drm.h` layouts. Hardware: a test
client (`amdgpu-info`, in this recipe) sends the scheme call directly
(metadata = ioctl nr, as relibc does) and prints the answers.
Review notes kept for later: driver-graphics panics on some malformed calls
(empty metadata, bad mmap offset); the panic hook parks, so memory stays
safe but the node dies: harden it in M5c. `daemon.ready()` comes after the
self-tests, so pcid-spawner waits for them, and a park before it stalls
the drivers started after amdgpud: revisit for bare metal. Nobody drains
the IH while serving: M5b's fences will.

M5a on hardware (2026-12-13): amdgpu-info PASS, every check: VERSION amdgpu
3.59.0; DEV_INFO 0x6810 family 110, external_rev 0x15, 20 CUs, 8 RBs, xclk
27 MHz, VRAM 2048 MiB GDDR5 256-bit (256 MiB visible), GTT 1024 MiB;
GFX 6.0 and DMA 1.0 rings; firmware ME 0x91 PFP 0x54 CE 0x3d RLC 0x7 MC
0xa47500; whitelist enforced (EFAULT), SE 4 refused; GPU clock counter at
27 MHz. Two findings: GB_ADDR_CONFIG read back 0x10000000 after 0x12011003
was written, so INFO now reports the programmed values as Linux does
(tile modes too) and logs a mismatch. And driver-graphics registers every
scheme as a display with inputd: VTs 1 and 2 moved to the render-only node
and fbbootlogd/fbcond aborted on its missing dumb-buffer capability (serial
unaffected). Fixed by `redox-graphics-render-only.patch` (base): an adapter
whose `render_only()` is true does not register with inputd nor disable
graphical debug. Second run: console stays on vesad (login prompt, no
fbcond/fbbootlogd abort), INFO reports GB_ADDR_CONFIG 0x12011003 while the
register reads 0x10000000, amdgpu-info PASS.

**M5b Buffers, VM, submission.** GEM_CREATE (GTT, then VRAM), GEM_MMAP,
per-client VM (VMID 1-15 page tables, `amdgpu_vm.c`), GEM_VA, CTX, BO_LIST,
CS (IB chunks on the gfx and DMA rings, fence chunk), WAIT_CS. Hardware:
the test client maps a BO, submits an IB that writes it, waits, checks.

M5b in two hardware steps:
- **M5b1 buffers.** GEM_CREATE (GTT: physically contiguous system pages;
  VRAM: the VRAM allocator, CPU-visible ones mapped through BAR0, which
  also answers risk R5), GEM_MMAP (driver-graphics' fake offset),
  GEM_WAIT_IDLE (idle: nothing runs yet), GEM_CLOSE (driver-graphics).
  Hardware: amdgpu-info creates GTT and VRAM BOs, maps them twice, checks
  a pattern written through one mapping reads back through the other.
  Review (independent, before hardware): fixed: mmap ignored the BO size,
  so a 4 KiB VRAM BO could map all of BAR0 (GART table, rings) and any
  made-up offset panicked the daemon (`redox-graphics-mmap-bounds.patch`);
  GTT had no total cap and VRAM requests fell back to GTT unchecked (now
  capped at gtt_size); GEM_WAIT_IDLE now leaves `domain` 0 like Linux;
  CPU-domain BOs are placed (as GTT). Two mappings in one process may
  alias through the cache, so the client also prints the digest it
  expects and amdgpud logs the digest it reads through its own BAR0
  mapping on release: equal means the writes reached VRAM. Accepted
  risks: a client mapping outlives GEM_CLOSE (Linux zaps it with
  `drm_vma_node_unmap`; Redox has no revocation, so freed VRAM may be
  reused while still mapped: quarantine or revocation before M5c);
  alignment above a page is ignored (M5b2, tiling); BOs of 256 MiB and
  more cannot be mapped (driver-graphics' fake-offset stride).
  Hardware (FirePro D300 by VFIO): amdgpu-info PASS. GTT and VRAM BOs of
  64 KiB create, map twice, read zero, read back 16384 of 16384 words;
  usage up by 64 KiB and back after GEM_CLOSE; refusals as Linux (EINVAL,
  ENOMEM, ENOENT). amdgpud's BAR0 digest of the released VRAM BO
  (0xe6b40000) equals the client's: a client mapping of BAR0 reaches VRAM
  (risk R5 answered for CPU-visible VRAM).
- **M5b2 VM and submission.** Design:
  - *Per-client VM*: created on a client's first GEM_VA or CS. One VMID per
    client, 1..=15, fixed for its life (Linux shares VMIDs dynamically; a
    16th client gets ENOSPC, recorded). PD and PTs in CPU-visible VRAM,
    updated by the CPU through BAR0 (Linux's `vm_update_mode` CPU path),
    then an HDP flush; `vm::PageTables` computes the writes. PTEs: VRAM
    as the offset in VRAM (radeon `si_vm_init`: vram_base_offset 0), GTT
    as the bus address with SYSTEM|SNOOPED; PDEs and the base register
    take MC addresses. A mapping holds its BO (`Arc`) until unmapped.
  - *Ioctls*: GEM_VA (MAP/UNMAP/CLEAR/REPLACE, Linux's checks and
    errnos; PRT refused), CTX (ALLOC/FREE/QUERY_STATE(2), priorities
    above NORMAL EACCES as without CAP_SYS_NICE), CS, WAIT_CS. BO_LIST
    is not implemented: Mesa sends a BO_HANDLES chunk instead.
  - *CS wire format* (relibc flattens it in M5c): the 24-byte
    `drm_amdgpu_cs_in` (its `chunks` pointer ignored), then per chunk
    `chunk_id`, `length_dw` and `length_dw` dwords of data inline; a
    BO_HANDLES chunk carries its `drm_amdgpu_bo_list_in` then the
    entries. The `out.handle` overwrites the first 8 bytes. Chunks: IB
    (GFX ring 0 only; DMA later), BO_HANDLES, DEPENDENCIES (checked,
    then satisfied by the single in-order ring), CP_GFX_SHADOW (ignored);
    FENCE and SYNCOBJ_* refused until M5c.
  - *Job frame* (`amdgpu_ib_schedule` for gfx_v6_0): pipeline sync on
    the previous fence, VM flush (PD base + invalidate + wait +
    PFP_SYNC_ME), HDP flush, context control, the IBs (VMID in the IB
    packet; PREAMBLE IBs always run, as in v6.12), HDP invalidate,
    interrupting fence. Handles are per context (Linux:
    per entity), 1-based, a window of 32 (amdgpu_sched_jobs); older ones
    count as signaled.
  - *Waits*: the daemon polls the fence writeback, draining the IH
    meanwhile (VM-fault IVs read and clear VM_CONTEXT1_PROTECTION_FAULT_*,
    kept per VMID for INFO GPUVM_FAULT), capped at the client's timeout
    and at 10 s (Linux's gfx job timeout; logged as a hang). The daemon
    is single-threaded: a wait blocks the other clients (M5c+).
  - *Review* (independent, before hardware), fixed: the test IB used
    WRITE_DATA DST_SEL(5), which SI lacks (now DST_SEL(1), as radeon and
    Mesa do on GFX6); a refused REPLACE had already cleared the range
    (now verified first, as `amdgpu_vm_bo_replace_map`); a client closing
    with a hung job dropped its VM and BOs while the GPU might use them
    (now kept as a zombie, VMID included); PTE write failures could drop
    BOs still in PTEs (now kept); GEM_WAIT_IDLE answered idle with jobs
    in flight (now waits for the ring: a superset of the BO's fences);
    preamble skipping keyed on reusable ctx ids (dropped, as v6.12);
    GET_STABLE_PSTATE with flags is EINVAL. Accepted: WAIT_CS on an
    infinite timeout answers busy after 10 s (Linux resets the GPU and
    signals the fence with an error; no reset here yet); GEM_CLOSE leaves
    the BO's mappings (driver-graphics has no hook; Linux removes them;
    Mesa unmaps first); IB size 0 or not a dword multiple is EINVAL
    (Linux truncates); IBs are not parsed, so a client IB can write
    privileged registers such as a VMID's page-table base (Linux amdgpu
    does not parse SI IBs either; radeon's `si_ib_parse` did): risk R6.
  - *Hardware test*: amdgpu-info maps an IB BO and two target BOs (GTT,
    VRAM), submits an IB of WRITE_DATA packets through its VM, waits,
    checks the targets through mmap; then an IB writing an unmapped VA:
    the job completes, GPUVM_FAULT reports the address, a further job
    still runs; plus the refusals.

  Hardware (FirePro D300 by VFIO): amdgpu-info PASS. Client VM on VMID 1
  (PD 128 KiB at MC 0xf400212000); one IB wrote 16 words into a GTT and
  a VRAM BO through the VM, job done in 104 us, both read back through
  mmap; a write to unmapped 0x800000 faulted (VMID 1, client id 0x30,
  protections 0x2, status 0x03030002), the job still completed (9.8 ms:
  the faulting write's retries), GPUVM_FAULT reported the page, and the
  next job ran in 100 us; refusals as Linux; VM freed on close.

**M5c relibc and libdrm.** What Mesa 24.0's amdgpu winsys and libdrm
2.4.125's libdrm_amdgpu send, checked in their sources: every gfx CS
carries a user FENCE chunk; syncobjs are optional (no DRM_CAP_SYNCOBJ:
radeonsi only loses fence fds); libdrm asks GET_CLIENT only of non-render
nodes; GEM_METADATA on export, GEM_OP(GET_GEM_CREATE_INFO) on import. In
two hardware steps:
- **M5c1 the libdrm path.** Driver: the FENCE chunk (`amdgpu_cs_p1_user_fence`:
  a one-page BO, offset <= size - 8; the BO gets a GART mapping, as Linux
  pins it in GTT, and the frame gains a 64-bit, non-interrupting fence of
  the job's handle before the ring fence), GEM_METADATA (kept per BO),
  GEM_OP (GET_GEM_CREATE_INFO, SET_PLACEMENT). relibc
  (`redox-amdgpu-ioctl.patch`): driver ioctls (0x40..=0x55) on an fd whose
  path is `display.amdgpu` go to an amdgpu marshaller, the rest as before;
  INFO and GEM_OP's pointers are carried inline and copied back; CS is
  flattened into M5b2's format; BO_LIST, WAIT_FENCES, USERPTR and
  FENCE_TO_HANDLE are sent as their structs and refused by the driver.
  libdrm: `-Damdgpu=enabled` with amdgpu.ids. Hardware: a C client on
  libdrm_amdgpu (`amdgpu_device_initialize`, `amdgpu_query_gpu_info`,
  BO alloc/map/VA, `amdgpu_cs_submit` with a user fence,
  `amdgpu_cs_query_fence_status`), as libdrm's CUnit `amdgpu_test` needs
  CUnit, which Redox lacks.
- **M5c2a hardening.** All in driver-graphics, as the base patch `redox-graphics-hardening.patch`, plus amdgpud:
  - **Mappings keep their BO.** A client mapping holds the scheme file open (the kernel's `GrantFileRef`) and is reported back through `munmap` (`kfunmap`). So each handle keeps the BO of every mapped range until that range is unmapped, as Linux's vma keeps its GEM reference.
    - Fixes M5b1's risk: freed VRAM still mapped by a client after GEM_CLOSE.
    - The range bookkeeping is a pure module, tested on the host.
  - **GEM_CLOSE hook.** `GraphicsAdapter::buffer_closed(client, &buffer)`. amdgpud uses it to unmap the BO from the client's VM, as `amdgpu_gem_object_close` does (M5b2's risk).
  - **No panics on client input:**
    - a call with no metadata
    - a dup with an empty buffer
    - GET_PLANE with an unknown id
  - **Latency.** amdgpu-drm-test times submit and wait separately: 3 ms through libdrm, against 0.2 ms for amdgpu-info's raw calls.
  - **Hardware.** amdgpu-info checks:
    - VRAM usage stays up after GEM_CLOSE of a mapped BO, and drops after munmap.
    - A closed BO's VA can be mapped again.
    - The malformed calls are refused and the node keeps serving.
- **M5c2b syncobjs.** Mesa 24's amdgpu winsys uses binary syncobjs:
  - create, destroy, wait
  - import by fd
  - export and import as a sync_file
  - FENCE_TO_HANDLE
  - the CS SYNCOBJ_IN/OUT chunks

  Timeline syncobjs come only through libdrm helpers. A syncobj wait can wait for a submit (WAIT_FOR_SUBMIT) that only another request can make, and every wait today blocks the single-threaded daemon, WAIT_CS's included. So waits come first:
  - **M5c2b1 deferred waits.**
    - driver-graphics opts in to scheme-utils' `ReadinessBased` handler: a request that returns EWOULDBLOCK is parked and run again on `poll_pending`. Other drivers keep `Blocking`.
    - amdgpud's serve loop wakes on three things: the scheme, a pipe its IRQ thread writes after each interrupt, and a `/scheme/time` timer armed for the earliest parked deadline. On each wake it drains the IH and re-polls.
    - WAIT_CS and GEM_WAIT_IDLE answer when the fence signals or the absolute deadline passes, and park otherwise. M5b2's 10 s cap stays as the hang limit, counted from the job's submit.
    - GEM_VA's and GEM_CLOSE's idle waits stay blocking; they are bounded.
    - Hardware:
      - the libdrm latency without the FENCE chunk
      - a wait that parks
      - a second client served while the first waits
  - **M5c2b2 binary syncobjs in a process** (done, hardware test pending).
    - driver-graphics (`redox-graphics-syncobj.patch`), for drivers that opt in with `GraphicsAdapter::syncobjs()`: a per-handle table of syncobjs, each holding `Signaled` or a 64-bit adapter fence. CREATE (with CREATE_SIGNALED), DESTROY, RESET, SIGNAL, and WAIT, deferred, with WAIT_ALL, WAIT_FOR_SUBMIT, an absolute CLOCK_MONOTONIC deadline, and first_signaled. The wait logic (`syncobj.rs`) is pure and host-tested. Other drivers answer EINVAL as before.
    - QUERY and the timeline ioctls are not implemented (M5c2b4). Mesa 24's radeonsi does not use them.
    - amdgpud: ring fences are extended to 64 bits (`emitted64`, `extend_seq`). SYNCOBJ_OUT installs the job's fence. SYNCOBJ_IN is checked (ENOENT for an unknown syncobj, EINVAL for one without a fence, as Linux) but needs no wait on the one in-order ring. All checks run before anything is written to the ring. FENCE_TO_HANDLE(GET_SYNCOBJ) gives a syncobj of a job's fence, or a signalled one for a retired seq.
    - relibc marshals WAIT, RESET and SIGNAL, which carry handle arrays (`marshal.rs`).
  - **M5c2b3 sharing** (done, hardware test pending).
    - Syncobj fds use the PRIME mechanism: HANDLE_TO_FD is a `dup` of the DRM fd (`[0xC1][handle][flags]`) that gives a syncobj-file or sync_file resource; FD_TO_HANDLE is a call carrying `[drm fd, fd]`. A sync_file polls readable once its fence signals: driver-graphics posts the events on IRQ and timer wakes. IMPORT_SYNC_FILE installs its fence in an existing syncobj.
    - A dmabuf fd polls readable once its BO's last job is done (`buffer_fence`), as a Linux dmabuf's implicit fence does.
    - PRIME import returns the handle the client already has for that BO, as Linux does and libdrm_amdgpu's `amdgpu_bo_import` relies on. This is opt-in (`prime_import_reuses_handle`) so virtio-gpud keeps its behaviour.
    - FENCE_TO_HANDLE's GET_SYNCOBJ_FD and GET_SYNC_FILE_FD are composed in relibc: a syncobj, then its export, then destroy.
    - DRM_CAP_SYNCOBJ is advertised only for drivers that opt in (amdgpud), so Mesa never meets half an implementation. With it Mesa 24 turns on EGL_ANDROID_native_fence_sync and the CS syncobj chunks.
  - **M5c2b4 timeline syncobjs** (RADV, compositor explicit sync).

**M5d Mesa.** radeonsi, then RADV (needs the R3 decision on LLVM or a
newer Mesa with ACO-only builds).

- **M5d1 radeonsi builds and renders.** Mesa 24.0.8 with radeonsi against LLVM 21:
  - **LLVM:** llvm21 builds the AMDGPU target on x86. The cross `llvm-config` answers from the build host's LLVM, so Mesa's recipe wraps it: AMDGPU components are listed, and dropped from library queries (libLLVM-21 has them). radeonsi is added only for dynamic x86 builds.
  - **Libraries:** libdrm_radeon; libelf (elfutils, libelf only, with build-time shims for relibc's missing `libintl.h`, `byteswap.h`, `ar.h` and `search.h`, and elfutils' own `elf.h` as `<elfutils/elf.h>`, since relibc's lacks types libelf's users need).
  - **Mesa patch** `redox-radeonsi.patch`: the loader maps kernel driver "amdgpu" to radeonsi (no PCI ids on Redox); PCI bus info only from a PCI device; drm.h's ioctl macros from `sys/ioctl.h`; no `open_memstream` (debug dumps skipped); LLVM 21's `setTargetTriple`; no dma-buf names.
  - **Test** `amdgpu-gl-test`: GBM on the render node, EGL's GBM platform, a surfaceless GLES2 context, an RGBA8 framebuffer cleared and then drawn into with a compiled shader, pixels read back. On the Linux host's own Pitcairn (Linux radeonsi) it passes; with llvmpipe forced it fails the renderer check. amdgpu-info runs it, with a 120 s limit per client test.
  - **Hardware (2026-12-14):** amdgpu-info PASS. `AMD Radeon R9 200 Series (radeonsi, pitcairn, LLVM 21.1.2, DRM 3.59)`, OpenGL ES 3.2, Mesa 24.0.8. EGL initialize 22 ms, context 4 ms, clear 41 ms, compile + link + draw 25 ms; every pixel as on the host.
  - **Seen, to follow up:**
    - Each VRAM BO release at teardown took about 250 ms (six in 1.25 s). Cause: amdgpud's release log read every dword of the BO through uncached BAR0 for a digest (about 250 ns a read, so a 4 MiB BO took about 250 ms). The waits on close are bounded and the jobs were already done. Fixed: the digest is taken only for BOs up to 64 KiB (`gem::wants_release_digest`), which still covers amdgpu-info's checks.
    - About 4 s from the open to GBM. The serial log has amdgpud idle between the drm-test's end and radeonsi's first VM: the time is process start, linking, and loading radeonsi_dri.so (the 24 MB megadriver) and the 122 MB libLLVM from disk. amdgpu-gl-test now times `dlopen` of the driver and `gbm_create_device` separately to confirm.
    - Mesa warns that it cannot tell whether two DRM fds share a file description (relibc has no kcmp); harmless with one fd.
    - On the host, Mesa 26's radeonsi used only INFO, GEM_CREATE, GEM_MMAP, GEM_VA, CTX, CS, VERSION, GET_CAP, GEM_CLOSE and syncobjs for this test; Mesa 24 uses syncobjs only if DRM_CAP_SYNCOBJ is set, which amdgpud sets from M5c2b3.
- **M5d2 COSMIC on amdgpud** (prepared). `config/x86_64/cosmic-amdgpu.toml` is cosmic-dev plus amdgpud, the source llvm21 (cosmic-dev's prebuilt one has no AMDGPU target) and radeonsi; the screen stays on vesad. `tools/vfio-gpu-cosmic.sh` boots it with the FirePro passed through and the VM's std VGA in a window. What remains:
  - cosmic-comp's Redox backend renders on the EGL device of its display scheme (vesad: none, so llvmpipe), and advertises linux-dmabuf only when it has a hardware render node. To render on amdgpud while scanning out on vesad it needs to pick the render node by itself, and to copy each frame into the vesad framebuffer (a CPU read of a GTT BO). That is a cosmic-comp change.
  - Wayland GL clients then get amdgpud dmabufs through linux-dmabuf. amdgpu-gl-test checks that path between two processes.

### M6 Power management (SI DPM / SMC)
- Linux: `pm/legacy-dpm/si_dpm.c` (8k lines), `si_smc.c` (SMC SRAM upload,
  `si_load_smc_ucode`), `legacy_dpm.c`, powerplay table parsing from ATOM
  `PowerPlayInfo`. MIT.
- Without M6 the GPU stays at VBIOS boot clocks (works, slow, fan control by
  SMC defaults). Tests: PowerPlay table parser, SMC state-table builders (H);
  clocks/thermals/fan (V). UVD 3.1 / VCE 1.0 are post-M6 and optional.

## 6. Firmware

Linux amdgpu now loads SI firmware from `amdgpu/` (not `radeon/`), with the
amdgpu `common_firmware_header`. Pitcairn (rev 0x00 => not the `_k` SMC):

| File | Used by | Notes |
| --- | --- | --- |
| `amdgpu/pitcairn_pfp.bin` | gfx_v6_0 (PFP) | |
| `amdgpu/pitcairn_me.bin` | gfx_v6_0 (ME) | symlink to `hainan_me.bin` in linux-firmware |
| `amdgpu/pitcairn_ce.bin` | gfx_v6_0 (CE) | symlink to `hainan_ce.bin` |
| `amdgpu/pitcairn_rlc.bin` | gfx_v6_0 (RLC) | |
| `amdgpu/pitcairn_mc.bin` | gmc_v6_0 | `si58_mc.bin` instead if `MC_SEQ_MISC0[31:24] == 0x58` |
| `amdgpu/pitcairn_smc.bin` | si_dpm (M6) | `pitcairn_k_smc.bin` only for rev 0x81 of 6810/6811 |
| `amdgpu/pitcairn_uvd.bin`, `amdgpu/vce_1_0_0.bin` | optional, later | uvd is a symlink to `oland_uvd.bin` |

- Licence: `LICENSE.amdgpu` in linux-firmware: redistribution in binary form
  permitted, no modification / reverse engineering, notice must be kept.
  OK to ship in a Redox package (Linux distros do); the package must install
  the licence text. (Confirm in linux-firmware's `WHENCE` which licence line
  covers the `amdgpu/pitcairn_*` entries; older `radeon/` copies are under
  `LICENSE.radeon`, same terms.)
- Recipe: the `amdgpu` recipe's build script fetches single files from
  linux-firmware at commit `c46910a4cbd8332ac45205424c5383dfbcb99ac5` (tag
  20261124) with curl, checks SHA-256 (`sha256sum -c`), and installs them to
  `/usr/lib/firmware/amdgpu/` and the licence to
  `/usr/share/doc/amdgpud/LICENSE.amdgpu` (in linux-firmware it is
  `LICENSES/LICENSE.amdgpu`; WHENCE lists `amdgpu/pitcairn_mc.bin` and
  `amdgpu/si58_mc.bin` under it). M2 needs only the MC files:
  `pitcairn_mc.bin` 620ba646..46f9, `si58_mc.bin` 5c97da8a..ec9b,
  `LICENSE.amdgpu` 57287259..2eee. The GFX/SMC files join the list in M4/M6
  (or move to a separate firmware recipe then). Additionally verify each blob's header in the driver
  (`amdgpu-logic` firmware validator) before upload; never trust sizes from
  the blob. The daemon reads firmware from the filesystem
  (`/scheme/initfs` is not needed: amdgpud starts after rootfs).

## 7. ioctls Mesa and libdrm_amdgpu issue (Mesa 24.0.8, libdrm 2.4.125)

Collected by grepping `recipes/libs/mesa/source/src/{amd,gallium/winsys/amdgpu,
gallium/drivers/radeonsi}` (45 distinct `amdgpu_*` libdrm calls) and
`recipes/libs/libdrm/source/amdgpu/*.c`.

**amdgpu driver ioctls: 16** (+3 USERQ ioctls only for GFX11+, not needed):

| Milestone | ioctl (nr) | Used for |
| --- | --- | --- |
| M2 | `GEM_CREATE` (0x00), `GEM_MMAP` (0x01), `GEM_VA` (0x08), `GEM_OP` (0x10), `GEM_METADATA` (0x06), `GEM_WAIT_IDLE` (0x07), `VM` (0x13) | BOs, VA map/unmap/replace/clear, tiling metadata, reserve VMID |
| M2 (optional) | `GEM_USERPTR` (0x11) | GL_AMD_pinned_memory, VK_EXT_external_memory_host: return ENOSYS at first |
| M3 | `WAIT_CS` (0x09), `WAIT_FENCES` (0x12), `FENCE_TO_HANDLE` (0x14) | fence waits, fence to syncobj/sync_file |
| M4/M5 | `CTX` (0x02: ALLOC/FREE/QUERY_STATE(2)/STABLE_PSTATE), `BO_LIST` (0x03), `CS` (0x04: chunks IB, FENCE, DEPENDENCIES, BO_HANDLES, SYNCOBJ_IN/OUT, SYNCOBJ_TIMELINE_WAIT/SIGNAL; CP_GFX_SHADOW is GFX11), `SCHED` (0x15: context priority override) | submission |
| M0..M5 | `INFO` (0x05) | see below |

`INFO` queries used: ACCEL_WORKING, DEV_INFO, HW_IP_INFO, HW_IP_COUNT,
FW_VERSION (GFX_ME/PFP/CE/MEC/RLC, UVD, VCE, ...), VRAM_GTT, MEMORY,
VRAM_USAGE, VIS_VRAM_USAGE, GTT_USAGE, GDS_CONFIG, READ_MMR_REG (must enforce
`si_allowed_read_registers`), SENSOR (GFX_SCLK, GFX_MCLK, GPU_TEMP, ...),
TIMESTAMP, NUM_BYTES_MOVED, NUM_EVICTIONS, NUM_VRAM_CPU_PAGE_FAULTS,
GPUVM_FAULT, MAX_IBS, VIDEO_CAPS (DECODE/ENCODE), CRTC_FROM_ID.

**Generic DRM ioctls: 21** (beyond KMS, which driver-graphics already has):
`VERSION` 0x00 (name must be "amdgpu", major 3; Mesa gates features on
minor: >=27 required, 36/40/41/48 change behaviour; Linux today is 3.65),
`GET_UNIQUE` 0x01, `GET_CLIENT` 0x05, `GEM_CLOSE` 0x09, `GEM_FLINK` 0x0a,
`GEM_OPEN` 0x0b, `GET_CAP` 0x0c (`SYNCOBJ`, `SYNCOBJ_TIMELINE`, `ADDFB`),
`SET_CLIENT_CAP` 0x0d, `PRIME_HANDLE_TO_FD` 0x2d, `PRIME_FD_TO_HANDLE` 0x2e,
`SYNCOBJ_CREATE` 0xBF, `_DESTROY` 0xC0, `_HANDLE_TO_FD` 0xC1 (incl.
EXPORT_SYNC_FILE), `_FD_TO_HANDLE` 0xC2 (incl. IMPORT_SYNC_FILE), `_WAIT`
0xC3, `_RESET` 0xC4, `_SIGNAL` 0xC5, `_TIMELINE_WAIT` 0xCA, `_QUERY` 0xCB,
`_TRANSFER` 0xCC, `_TIMELINE_SIGNAL` 0xCD.
Already handled by driver-graphics today: VERSION, GET_UNIQUE, GET_CAP,
SET_CLIENT_CAP, GEM_CLOSE (virtio path), PRIME_*.

## 8. VBIOS on the Mac Pro, and under VFIO

- Linux `amdgpu_get_bios_dgpu` order: ATRM (ACPI method) -> **ACPI VFCT** ->
  SPM -> VRAM copy -> PCI ROM resource / platform ROM -> `read_bios_from_rom`
  (SMC ROM_INDEX/ROM_DATA) -> "disabled" ROM BAR.
- This Mac: ACPI has a `VFCT` table (APPLE Apple00, 131232 bytes, likely both
  GPUs' images) and Linux logs "Fetched VBIOS from VFCT". The PCI expansion
  ROM BAR is 128 KiB and disabled; whether it holds a usable legacy ATOM image
  is unknown (reading `/sys/.../rom` and the VFCT table both need root).
- VFCT entries match on vendor/device and the **bus number at firmware POST**
  (Linux uses the upstream bridge's `fw_sec_busnr`). The Redox driver must
  match against the bus number the firmware saw, not a renumbered one.
- Bare-metal Redox: read `/scheme/acpi/tables/VFCT` (acpid already exposes
  tables), pick the entry for this GPU, validate with `VbiosImage::parse`.
- **QEMU/VFIO**: the guest has no VFCT. Options: (1) the user dumps the image
  once as root (VFCT, or `/sys/bus/pci/devices/0000:02:00.0/rom`) and passes
  it with `-device vfio-pci,host=02:00.0,romfile=...`, so the guest reads it
  from the ROM BAR; (2) the daemon also accepts a VBIOS file path (for
  development only). Under VFIO the GPU is **not POSTed** (only the boot GPU
  is), so the ATOM interpreter must run `ASIC_Init` (M0c).

## 9. Testing strategy

- Host: `cargo test` in `source/logic` via the podman helper (98 tests at
  end of M0's host part, 188 after M2/M3's, 236 with the M2 bring-up logic; `cargo clippy --all-targets -D warnings` and
  `cargo fmt --check` clean). The daemon is only type-checked for
  `x86_64-unknown-redox` (`cargo check -Zbuild-std`), never run on the host. Synthetic
  fixtures only (no AMD VBIOS or firmware bytes in the repo). Target >= 80%
  line coverage of `amdgpu-logic` (no llvm-cov in the container yet; adding
  `llvm-tools` to the shared toolchain needs the user's OK).
- Seeded fuzz/property tests (`ih_fuzz`, `mem_fuzz`, `vm_pt`, `fence`) take
  `AMDGPU_FUZZ_ITERS=<n>` for longer soaks (`--release`); the ATOM fuzz test
  keeps its own `ATOM_FUZZ_ITERS`.
- Register-level IP code: run against a mock `RegisterIo` that records
  writes and scripts reads; compare to sequences derived from the Linux code.
- Hardware: VFIO of 02:00.0 into Redox QEMU (user runs it). Per milestone, a
  `amdgpud --selftest <step>` mode that prints PASS/FAIL lines to the log so
  the user can run it and paste results.

## 10. Risks and open questions

- **R1 Display testing.** On this machine every connector of 02:00.0
  (`card1-DP-1..6`) is disconnected; the monitor is on 06:00.0 (`card2-DP-10`,
  the boot GPU). VFIO of 02:00.0 can test M0, M2-M5 but **not M1 scanout**.
  Decision needed: test M1 on bare-metal Redox with 06:00.0, or pass through
  06:00.0 (host loses its display), or accept headless-only until bare metal.
- **R2 Two GPUs.** One daemon per GPU (pcid-spawner starts one per device),
  scheme names `display.amdgpu-<bdf>`; which one is primary for the console;
  render-only use of the second GPU through PRIME.
- **R3 Mesa needs LLVM with the AMDGPU target.** Mesa 24.0.8 radeonsi and RADV
  both require LLVM's `amdgpu` component at build time; Redox `llvm21`
  builds only X86 and Mesa is currently built `-Dllvm=disabled` for virgl.
  Options: add AMDGPU to `LLVM_TARGETS_TO_BUILD` (bigger LLVM, longer cook),
  or move to a newer Mesa where RADV (ACO) / radeonsi (ACO) build without
  LLVM (verify version). GL could also go through Zink on RADV.
- **R4 relibc/driver-graphics changes** (section 2) are shared with the
  virtio-gpu path; must not regress virgl. Coordinate with whoever owns that.
- **R5 Mapping VRAM (BAR0) into clients.** `mmap_prep` returns a driver
  address; whether the Redox kernel lets a scheme re-share physmapped device
  memory (WC) with a client must be verified early (spike in M2). Fallback:
  CPU-visible BOs in GTT only, VRAM only for GPU-local BOs.
- **R6 DMA and IOMMU.** Redox has no IOMMU support: the GPU can DMA anywhere
  in RAM on bare metal (VFIO confines it on the host). GTT pages must be
  pinned for their lifetime.
- **R7 sync_file / dma-fence semantics** on Redox (fds that become readable
  on signal) for syncobj export/import; RADV relies on timeline syncobjs.
- **R8 GEM_USERPTR** needs pinning another process's pages; Redox has no API.
  Plan: ENOSYS (Mesa degrades gracefully: features turn off).
- **R9 ATOM interpreter and POST** under VFIO: Pitcairn reset quirks (SI has
  no reliable function-level reset; a VM reboot may leave the GPU unusable
  until host reboot). The user may need to reboot the host between runs.
- **R10 Scale.** Roughly 55k lines of Linux C feed M0-M6 (si_dpm.c alone 8k,
  gfx_v6_0.c 3.8k, dce_v6_0.c 3.5k, amdgpu_vm.c 3.3k). Expect M0-M5 to be
  months of work; M6 can slip without blocking a usable desktop.

Decisions wanted from the user: R1 (how to test display), R3 (LLVM vs newer
Mesa), whether relibc/driver-graphics changes for section 2 may be made on
the `amdgpu` branch, and whether to add `llvm-tools` for coverage.

**M5c1 review (before hardware).**
- Fixed:
  - The user-fence GART pool is now 4096 pages instead of 64. Mesa keeps one fence BO per context.
  - GEM_METADATA with an unknown op returns 0, as Linux does.
  - relibc asks the fd's path only for nr 0x40..=0x55, so the virtio-gpu path pays less.
- Accepted:
  - A user-fence offset must be a multiple of 8.
  - `bo_info_size` must be a multiple of 4.
  - Dumb BOs report domain CPU.
  - SET_PLACEMENT leaves the allowed domains alone.
  - INFO copies the whole answer area in and back.
  - The virtio-gpu nrs in 0x40..=0x55 still pay one `fpath` call each.

**M5c1 hardware rounds.**
1. libdrm asked DRM_IOCTL_GET_CLIENT. Its node-type check runs `access("/dev/dri/renderD<minor>")`, which fails on Redox, so the node did not look like a render node. relibc now answers GET_CLIENT the way `drm_getclient` does for idx 0: authenticated, with the caller's pid.
2. GEM_VA was refused with EFAULT. libdrm 2.4.125's `drm_amdgpu_gem_va` is 64 bytes (timeline and userq fields added after Linux 6.12). The dispatcher now applies `drm_ioctl`'s size rule to fixed-size ioctls (`uapi::size`): the caller's bytes are zero-filled or cut to v6.12's size, and only the caller's size is copied back. libdrm's other structs match v6.12.
   - DEV_INFO is 448 bytes there and 440 here; INFO answers are already cut to `min(return_size, answer)`.
3. Bring-up logging: every refused amdgpu ioctl is logged at info level, except WAIT_CS's ETIME and INFO's ENOENT.
4. Metadata read back empty because the op values were swapped: amdgpu_drm.h has SET_METADATA 1 and GET_METADATA 2. The tests carried the same mistake and now use the header's values.
   - Everything else passed through libdrm:
     - BOs mapped into VMID 2.
     - Two jobs, each writing its word, with user fences 1 and 2 (3.0 and 4.2 ms including submit and wait).
     - A fence past the page is refused with EINVAL.
     - `amdgpu_bo_wait_for_idle` reports idle.
     - The VM is freed on close.
5. PASS on hardware, twice. amdgpu-drm-test reported 0 failed checks and amdgpu-info `RESULT: PASS`. Through libdrm, each job takes 2.6–4.3 ms from submit to its fence being seen, against M5b2's 100 µs in the driver; M5c2 looks at the submit/wait path.

**M5c2a review (before hardware).**
- Fixed:
  - **Mapping bookkeeping.** It recorded the unaligned mmap size, but the kernel unmaps whole pages, so pitch×height mappings never matched and leaked for the life of the fd. It is now an exact page count per buffer id; the fake offset encodes the id.
    - Host tests cover an unaligned map, overlapping maps and partial unmaps.
    - amdgpu-info maps the VRAM BO with an unaligned length.
  - **GEM_CLOSE waits only for the client's own last job.** Other VMIDs never use the client's VM. If that wait fails it logs at warn, and the VA stays taken.
  - **The close hook runs only when no other handle of the client names the BO.** PRIME import and GETFB hand out a second handle for a buffer the client may already hold; Linux reuses the handle.
  - **GETFB of a format other than XRGB/ARGB8888 was a `todo!()` panic.** It is now EINVAL.
- Corrected: amdgpu-info no longer claims to test a call without metadata or a plain dup. Neither reaches the scheme: redox-scheme always delivers metadata, and the kernel answers an empty dup itself.
- Accepted:
  - A mapping that fails in the kernel after `mmap_prep` keeps its pages counted until the fd closes.
  - Panics that depend on the driver: `set_plane(..).unwrap()` in `disable_planes_with_fb`, and dumb-buffer OOM.
  - GEM_VA's own idle waits are still global.
- **Hardware: PASS.**
  - The mapped VRAM BO (unaligned length) stays allocated and readable after GEM_CLOSE, and is freed at munmap: usage drops by 64 KiB.
  - A closed BO's VA maps again.
  - GETPLANE of an unknown plane is refused and the node keeps serving.
  - The libdrm jobs take 2.6 and 3.9 ms, with submit only 193 and 71 µs. The time is in the wait. M5c2b times a job without the FENCE chunk to tell user-fence GPU cost from the libdrm wait path.

**M5c2b1 review (before hardware).**
- Fixed:
  - **GEM_WAIT_IDLE now waits for the BO's own last job.** CS records the fence on each listed BO. It used to re-read the ring's newest fence on every re-run, so it could starve for ever behind a busy compositor.
  - **The job timeout runs from the job's submit or the ring's last progress, whichever is later** (drm_sched's TDR). A job queued behind long but healthy ones is no longer called hung. Each hang is logged once.
  - **The timer is armed after the first tick too, and re-armed after every fire,** whatever the daemon's clock reads.
  - **`deferred_waits` documents that only driver ioctls may return EWOULDBLOCK.**
  - **amdgpu-info's parked job is released by a Drop guard,** so a panic can't leave the ring waiting. A killed run still needs a reboot; the window is about 200 ms.
  - **The interrupt release is now asserted:** the parked wait must answer within 100 ms of the flag write.
- Accepted:
  - WAIT_CS with handle u64::MAX resolves "latest" again on each re-run.
  - A hung fence answers busy at once on every later wait. There is no ring reset, so a looping client spins.
  - `client_closed` and `buffer_closed` still wait synchronously, up to 10 s. To defer later: a teardown list drained in `service()`.
  - For deferred drivers, an unknown opcode is EOPNOTSUPP rather than ENOSYS.
- **Hardware: PASS.**
  - Parked waits:
    - A second fd is answered in 63 us while a WAIT_CS is parked.
    - Zero timeout: busy in 58 us.
    - 50 ms timeout: busy after 51 ms.
    - The parked WAIT_CS answers 60 us after the flag write, woken by the end-of-pipe interrupt.
  - libdrm job latency is 2.4 ms with or without the FENCE chunk, with submit about 0.1 ms. So it is neither the user fence nor the wait path; it lies between the ring and the fence. M5c2b2 times the daemon's steps.

**M5c2b2 and M5c2b3 (before hardware).**
- Tests:
  - Host: logic crate 581 tests (syncobj chunks, FENCE_TO_HANDLE, `extend_seq`, the marshalled WAIT/RESET/SIGNAL); driver-graphics' `syncobj.rs` 10 unit tests (`rustc --test`).
  - amdgpu-drm-test's `share.c`, through libdrm, passes against Linux amdgpu on the host's Pitcairn:
    - syncobj create, signal, reset and wait (WAIT_ALL, first_signaled, timeouts);
    - a job held on the GPU by a WAIT_REG_MEM: its sync_file and its dmabuf do not poll ready until it is released, then do;
    - a forked WAIT_FOR_SUBMIT waiter, answered once the job is submitted;
    - SYNCOBJ_IN/OUT and their refusals;
    - FENCE_TO_HANDLE in its three kinds;
    - PRIME reimport giving the same handle, and another process importing a dmabuf on its own fd (size by lseek, GEM_MMAP and dmabuf mmap, a write seen by the exporter).
  - amdgpu-gl-test's `gl-share.c`, through radeonsi, passes on the host: an EGL native fence fd that polls ready, imported back and waited on by the GPU and the CPU; a rendered texture exported as a dmabuf, imported by a second process as an EGLImage, and read back.
  - amdgpu-info: CS with an unknown syncobj is ENOENT; a timeline chunk stays EINVAL.
- Review fixed:
  - **A hung job's fence counts as signaled once its job timeout passes** (`signaled64`), as Linux's timeout handler signals it after a reset, so syncobj waits with Mesa's INT64_MAX timeout, sync_file and dmabuf polls end as WAIT_CS does. Until then the timer is armed for that moment, since a hung GPU raises no interrupts. The hang is logged once.
  - **GEM_WAIT_IDLE checks the BO's 64-bit fence first**: a BO idle for 2^31 jobs or more no longer looks like a future fence.
  - Test fixes: the forked syncobj waiter is timed from before the fork; gl-share checks its `dup`.
- Accepted:
  - **A parked WAIT re-reads the syncobjs' fences on each run**; Linux takes them when the wait starts. So a SIGNAL, RESET or newer SYNCOBJ_OUT on a syncobj under a parked wait changes what it waits for, and a RESET or DESTROY makes it fail. radeonsi creates a syncobj per fence and holds it while it waits, and a sync_file already captures its fence at export, so GL does not hit this. Vulkan reuses syncobjs: fix with M5c2b4 (a fence snapshot per parked request, which needs scratch space in the marshalled call).
  - PRIME import reuses the first handle found for the buffer; a client with several handles to one BO (GETFB, a KMS path amdgpud lacks) may get another than Linux would.
  - WAIT with zero handles or a nonzero pad is EINVAL; the relibc HANDLE_TO_FD/FD_TO_HANDLE path does not check `pad`; the syncobj fd's CLOEXEC is set just after the dup, not atomically; FENCE_TO_HANDLE's fd kinds ignore a failed destroy of their temporary syncobj. Mesa does none of these.
  - QUERY, the timeline ioctls, SYNC_IOC_MERGE on a sync_file and DMA_BUF_IOCTL_EXPORT_SYNC_FILE (compositor implicit sync) are not supported (EINVAL).
- Hardware steps: `sudo recipes/wip/drivers/amdgpu/source/tools/vfio-gpu-test.sh 300` on the amdgpu-test image. PASS is `[amdgpu-info] RESULT: PASS` with amdgpu-drm-test and amdgpu-gl-test reporting `0 check(s) failed`. Note the GL test's `dlopen` and `gbm_create_device` times and the release lines at teardown. Then, on the cosmic-amdgpu image, `sudo recipes/wip/drivers/amdgpu/source/tools/vfio-gpu-cosmic.sh`: the same RESULT line, with the desktop running on vesad.
