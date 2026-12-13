//! VBIOS display tables (M1): Object_Header display paths with their
//! DDC / HPD / router records, GPIO_I2C_Info, GPIO_Pin_LUT and the PPLL
//! limits from FirmwareInfo.
#![allow(clippy::indexing_slicing)]
#[path = "common/display_vbios.rs"]
mod fixture;

use amdgpu_logic::atom::VbiosImage;
use amdgpu_logic::display::vbios::{
    display_clocks, display_paths, has_dce_engine, hpd_from_gpio, i2c_buses, lookup_gpio,
    lookup_i2c, ConnectorType, GpioPin, Mux,
};
use fixture::*;

#[test]
fn ppll_limits_follow_amdgpu_atombios_get_clock_info() {
    let img = vbios();
    let vb = VbiosImage::parse(&img).unwrap();
    let c = display_clocks(&vb).unwrap();
    assert_eq!(c.ppll.reference_freq, 2700);
    assert_eq!(c.ppll.pll_out_min, 64_800, "0 defaults to 648 MHz");
    assert_eq!(c.ppll.pll_out_max, 120_000);
    // LCD limits fall back to the *unadjusted* output limits (0 and max).
    assert_eq!(
        (c.ppll.lcd_pll_out_min, c.ppll.lcd_pll_out_max),
        (0, 120_000)
    );
    assert_eq!((c.ppll.pll_in_min, c.ppll.pll_in_max), (1000, 1350));
    assert_eq!((c.ppll.min_post_div, c.ppll.max_feedback_div), (2, 0xfff));
    assert_eq!(c.max_pixel_clock, 40_000);
    assert_eq!(c.default_dispclk, 62_500, "<= 600 MHz becomes 625 MHz");
    assert_eq!(c.dp_extclk, 0);
}

#[test]
fn clocks_defaults_and_errors() {
    let mut img = vbios();
    put_u16(&mut img, FIRMWARE_INFO + 72, 0);
    put_u32(&mut img, FIRMWARE_INFO + 40, 50_000);
    put_u16(&mut img, FIRMWARE_INFO + 48, 500); // LCD min 500 MHz
    let vb = VbiosImage::parse(&img).unwrap();
    let c = display_clocks(&vb).unwrap();
    assert_eq!(c.max_pixel_clock, 40_000, "0 means 400 MHz");
    assert_eq!(c.default_dispclk, 60_000, "< 539 MHz becomes 600 MHz");
    assert_eq!(c.ppll.lcd_pll_out_min, 50_000);
    let bare = bare_vbios();
    assert!(display_clocks(&VbiosImage::parse(&bare).unwrap()).is_err());
}

#[test]
fn i2c_buses_decode_gpio_assignments() {
    let img = vbios();
    let vb = VbiosImage::parse(&img).unwrap();
    let buses = i2c_buses(&vb).unwrap();
    assert_eq!(buses.len(), 2);
    let b = &buses[1];
    assert_eq!(b.i2c_id, 0x91);
    assert!(b.hw_capable);
    assert!(!b.mm_i2c);
    assert_eq!(
        (b.mask_clk_reg, b.en_clk_reg, b.y_clk_reg, b.a_clk_reg),
        (0x1954, 0x1955, 0x1956, 0x1957)
    );
    assert_eq!((b.mask_data_reg, b.a_data_reg), (0x1958, 0x195B));
    assert_eq!((b.mask_clk_mask, b.en_clk_mask), (1 << 1, 1 << 9));
    assert_eq!(lookup_i2c(&vb, 0x90).unwrap().unwrap().mask_clk_reg, 0x1950);
    assert_eq!(lookup_i2c(&vb, 0x42).unwrap(), None);
}

#[test]
fn gpio_pins_map_to_hpd_pins() {
    let img = vbios();
    let vb = VbiosImage::parse(&img).unwrap();
    let pin = lookup_gpio(&vb, 8).unwrap().unwrap();
    assert_eq!(
        pin,
        GpioPin {
            id: 8,
            reg: 0x196D,
            shift: 8,
            mask: 1 << 8
        }
    );
    assert_eq!(hpd_from_gpio(&pin), Some(1));
    assert_eq!(
        hpd_from_gpio(&lookup_gpio(&vb, 7).unwrap().unwrap()),
        Some(0)
    );
    assert_eq!(hpd_from_gpio(&lookup_gpio(&vb, 9).unwrap().unwrap()), None);
    assert_eq!(lookup_gpio(&vb, 99).unwrap(), None);
    let p = |shift| GpioPin {
        id: 0,
        reg: 0x196D,
        shift,
        mask: 1 << shift,
    };
    let pins: Vec<_> = [0, 8, 16, 24, 26, 28, 4]
        .iter()
        .map(|&s| hpd_from_gpio(&p(s)))
        .collect();
    assert_eq!(
        pins,
        vec![Some(0), Some(1), Some(2), Some(3), Some(4), Some(5), None]
    );
}

#[test]
fn display_paths_like_get_connector_info_from_object_table() {
    let img = vbios();
    let vb = VbiosImage::parse(&img).unwrap();
    assert!(has_dce_engine(&vb).unwrap());
    let paths = display_paths(&vb).unwrap();
    assert_eq!(paths.len(), 2, "TV and unknown connectors are skipped");

    let dp = &paths[0];
    assert_eq!((dp.device_tag, dp.connector_id), (0x0008, CONN_DP));
    assert_eq!(dp.connector_type, ConnectorType::DisplayPort);
    assert_eq!(dp.connector_object_id(), 0x13);
    assert_eq!(dp.encoders.len(), 1);
    assert_eq!(
        (dp.encoders[0].object_id, dp.encoders[0].caps),
        (ENC_UNIPHY_A, 1)
    );
    assert_eq!(dp.ddc.as_ref().map(|b| b.i2c_id), Some(0x90));
    assert_eq!(dp.hpd.map(|h| (h.pin, h.plugged_state)), Some((0, 1)));
    assert!(dp.router.is_none());

    let hdmi = &paths[1];
    assert_eq!(hdmi.connector_type, ConnectorType::HdmiA);
    assert_eq!(hdmi.encoders[0].object_id, ENC_UNIPHY_B);
    assert_eq!(hdmi.ddc.as_ref().map(|b| b.i2c_id), Some(0x91));
    assert_eq!(hdmi.hpd.map(|h| h.pin), Some(1));
    let r = hdmi.router.as_ref().unwrap();
    assert_eq!(r.router_id, ROUTER);
    assert_eq!(
        (r.i2c.as_ref().map(|b| b.i2c_id), r.i2c_addr),
        (Some(0x91), 0x70)
    );
    assert_eq!(
        r.ddc_mux,
        Some(Mux {
            mux_type: 1,
            control_pin: 5,
            state: 2
        })
    );
    assert_eq!(
        r.cd_mux,
        Some(Mux {
            mux_type: 1,
            control_pin: 6,
            state: 4
        })
    );
}

#[test]
fn router_mux_state_follows_the_destination_index() {
    let mut img = vbios();
    // Swap the router's destinations: HDMI becomes destination 1.
    let s = OBJ + OBJ_RECORDS + 0x60;
    put_u16(&mut img, s + 4, CONN_DP);
    put_u16(&mut img, s + 6, CONN_HDMI);
    let vb = VbiosImage::parse(&img).unwrap();
    let paths = display_paths(&vb).unwrap();
    let r = paths[1].router.as_ref().unwrap();
    assert_eq!(r.ddc_mux.map(|m| m.state), Some(3));
}

#[test]
fn old_object_header_revision_has_no_paths() {
    let mut img = vbios();
    img[OBJ + 3] = 1; // content revision 1: Linux bails out
    let vb = VbiosImage::parse(&img).unwrap();
    assert!(!has_dce_engine(&vb).unwrap());
    assert!(display_paths(&vb).unwrap().is_empty());
    let bare = bare_vbios();
    assert!(display_paths(&VbiosImage::parse(&bare).unwrap())
        .unwrap()
        .is_empty());
}

#[test]
fn truncated_records_are_errors_not_panics() {
    let mut img = vbios();
    // Point the DP connector's records at the last byte of the image.
    put_u16(
        &mut img,
        OBJ + OBJ_CONNECTORS + 4 + 4,
        (IMAGE_SIZE - 1 - OBJ) as u16,
    );
    img[IMAGE_SIZE - 1] = 1; // an I2C record whose size byte is past the end
    let vb = VbiosImage::parse(&img).unwrap();
    assert!(display_paths(&vb).is_err());
}
