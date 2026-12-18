//! DRM_AMDGPU_GEM_CREATE argument validation (M2), as amdgpu_gem_create_ioctl,
//! amdgpu_gem_object_create and amdgpu_bo_create (size/alignment rounding,
//! amdgpu_bo_validate_size) do it, with constants from amdgpu_drm.h.
use amdgpu_logic::gem::{create, domain, validate_create, GemCreateIn, GemError, GemLimits};

const MIB: u64 = 1 << 20;

fn limits() -> GemLimits {
    GemLimits::si(2048 * MIB, 3072 * MIB)
}

fn req(size: u64, align: u64, domains: u64, flags: u64) -> GemCreateIn {
    GemCreateIn {
        bo_size: size,
        alignment: align,
        domains,
        domain_flags: flags,
    }
}

#[test]
fn uapi_constants() {
    assert_eq!(
        [domain::CPU, domain::GTT, domain::VRAM, domain::GDS],
        [1, 2, 4, 8]
    );
    assert_eq!(
        [domain::GWS, domain::OA, domain::DOORBELL],
        [0x10, 0x20, 0x40]
    );
    assert_eq!(domain::MASK, 0x7F);
    assert_eq!(create::VRAM_CONTIGUOUS, 1 << 5);
    assert_eq!(create::SETTABLE_MASK, 0x1_F6CF);
}

#[test]
fn vram_bo_is_page_rounded_and_cleared() {
    let p = validate_create(&req(0x1_0001, 0, domain::VRAM, 0), &limits()).unwrap();
    assert_eq!(p.size, 0x1_1000);
    assert_eq!(p.page_align, 1);
    assert_eq!(p.domains, domain::VRAM);
    assert_eq!(
        p.allowed_domains,
        domain::VRAM | domain::GTT,
        "VRAM may fall back"
    );
    assert_eq!(
        p.flags,
        create::VRAM_CLEARED | create::VRAM_WIPE_ON_RELEASE,
        "always cleared"
    );
}

#[test]
fn alignment_is_rounded_to_pages() {
    let l = limits();
    let p = validate_create(&req(4096, 64 * 1024, domain::GTT, 0), &l).unwrap();
    assert_eq!(p.page_align, 16);
    let p = validate_create(&req(4096, 256, domain::GTT, 0), &l).unwrap();
    assert_eq!(p.page_align, 1);
    let discard = req(4096, 0, domain::VRAM, create::DISCARDABLE);
    let p = validate_create(&discard, &l).unwrap();
    assert_eq!(p.allowed_domains, domain::VRAM, "discardable stays in VRAM");
}

#[test]
fn unknown_or_kernel_only_flags_are_rejected() {
    let l = limits();
    for f in [
        create::VRAM_CONTIGUOUS,
        create::CP_MQD_GFX9,
        create::PREEMPTIBLE,
        1 << 4,
        1 << 17,
        1 << 63,
    ] {
        let r = validate_create(&req(4096, 0, domain::VRAM, f), &l);
        assert_eq!(r.err(), Some(GemError::InvalidFlags), "{f:#x}");
    }
    let ok = create::CPU_ACCESS_REQUIRED | create::CPU_GTT_USWC | create::EXPLICIT_SYNC;
    assert!(validate_create(&req(4096, 0, domain::GTT, ok), &l).is_ok());
}

#[test]
fn domains_are_checked_like_amdgpu_gem_are_domains_valid() {
    let l = limits();
    let bad = [
        0x80,
        0x100,
        1 << 32,
        domain::VRAM | domain::GDS,
        domain::GDS | domain::GWS,
        domain::CPU | domain::OA,
    ];
    for d in bad {
        let r = validate_create(&req(4096, 0, d, 0), &l);
        assert_eq!(r.err(), Some(GemError::InvalidDomains), "{d:#x}");
    }
    for d in [
        0,
        domain::CPU,
        domain::GTT | domain::VRAM,
        domain::CPU | domain::GTT,
    ] {
        assert!(validate_create(&req(4096, 0, d, 0), &l).is_ok(), "{d:#x}");
    }
}

#[test]
fn encrypted_needs_tmz() {
    let r = validate_create(&req(4096, 0, domain::VRAM, create::ENCRYPTED), &limits());
    assert_eq!(r.err(), Some(GemError::TmzUnavailable));
    let tmz = GemLimits {
        tmz: true,
        ..limits()
    };
    assert!(validate_create(&req(4096, 0, domain::VRAM, create::ENCRYPTED), &tmz).is_ok());
}

#[test]
fn sizes_and_alignments_are_validated() {
    let l = limits();
    let cases = [
        (req(0, 0, domain::VRAM, 0), GemError::ZeroSize),
        (req(u64::MAX, 0, domain::VRAM, 0), GemError::Overflow),
        (req(u64::MAX - 4094, 0, domain::GTT, 0), GemError::Overflow),
        (req(4096, 3 * 4096, domain::VRAM, 0), GemError::BadAlignment),
        (req(4096, 1 << 31, domain::VRAM, 0), GemError::BadAlignment),
        (req(4096, u64::MAX, domain::VRAM, 0), GemError::BadAlignment),
        (req(2048 * MIB, 0, domain::VRAM, 0), GemError::TooLarge),
        (
            req(3072 * MIB, 0, domain::GTT | domain::VRAM, 0),
            GemError::TooLarge,
        ),
    ];
    for (r, e) in cases {
        assert_eq!(validate_create(&r, &l).err(), Some(e), "{:#x}", r.bo_size);
    }
    // GTT in the mask: only the GTT size counts (fallback must be possible).
    let big = req(2560 * MIB, 0, domain::GTT | domain::VRAM, 0);
    assert!(validate_create(&big, &l).is_ok());
    // CPU-only BOs are not checked against a manager size.
    assert!(validate_create(&req(1 << 40, 0, domain::CPU, 0), &l).is_ok());
}

#[test]
fn on_chip_domains_use_resource_units() {
    let l = GemLimits {
        gds_size: 0x1_0000,
        gws_size: 64,
        oa_size: 16,
        ..limits()
    };
    let p = validate_create(&req(6, 2, domain::GDS, 0), &l).unwrap();
    assert_eq!((p.size, p.page_align), (8 << 12, 4));
    assert_ne!(p.flags & create::NO_CPU_ACCESS, 0);
    let p = validate_create(&req(4, 2, domain::GWS, 0), &l).unwrap();
    assert_eq!((p.size, p.page_align), (4 << 12, 2));
    let r = validate_create(&req(17, 0, domain::OA, 0), &l);
    assert_eq!(r.err(), Some(GemError::TooLarge));
    let r = validate_create(&req(1 << 60, 0, domain::GWS, 0), &l);
    assert_eq!(r.err(), Some(GemError::Overflow));
    let r = validate_create(&req(4, 0, domain::GDS, create::VM_ALWAYS_VALID), &l);
    assert_eq!(r.err(), Some(GemError::GdsAlwaysValid));
}

#[test]
fn si_has_no_gds_gws_or_oa() {
    for d in [domain::GDS, domain::GWS, domain::OA] {
        let r = validate_create(&req(1, 0, d, 0), &limits());
        assert_eq!(r.err(), Some(GemError::TooLarge), "{d:#x}");
    }
}

#[test]
fn errors_map_to_linux_errno() {
    assert_eq!(GemError::InvalidFlags.errno(), 22);
    assert_eq!(GemError::ZeroSize.errno(), 22);
    assert_eq!(GemError::TooLarge.errno(), 12);
}

#[test]
fn release_digest_only_for_small_bos() {
    use amdgpu_logic::gem::{wants_release_digest, RELEASE_DIGEST_MAX};
    // amdgpu-info's 64 KiB test BOs keep their digest.
    assert!(wants_release_digest(64 << 10));
    assert!(wants_release_digest(4096));
    // Mesa's slabs and textures (MiBs) are not read back through BAR0.
    assert!(!wants_release_digest(RELEASE_DIGEST_MAX + 4096));
    assert!(!wants_release_digest(4 << 20));
}
