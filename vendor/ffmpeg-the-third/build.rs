use std::env;

fn main() {
    // FFmpeg API versions are detected by ffmpeg-sys-the-third and exposed as
    // DEP_FFMPEG_* metadata. They are compiler cfgs, not Cargo features.
    for cfg in [
        "ffmpeg_4_0",
        "ffmpeg_4_1",
        "ffmpeg_4_2",
        "ffmpeg_4_3",
        "ffmpeg_4_4",
        "ffmpeg_5_0",
        "ffmpeg_5_1",
        "ffmpeg_6_0",
        "ffmpeg_6_1",
        "ffmpeg_7_0",
    ] {
        println!("cargo:rustc-check-cfg=cfg({cfg})");
    }

    // Register FFmpeg API availability cfgs even when the detected headers
    // report that an API is unavailable. Only the metadata loop below enables
    // cfgs that are actually present.
    for cfg in [
        "ff_api_xvmc",
        "ff_api_vdpau",
        "ff_api_vaapi",
        "ff_api_voxware",
        "ff_api_vima_decoder",
        "ff_api_motion_est",
        "ff_api_quant_bias",
    ] {
        println!("cargo:rustc-check-cfg=cfg({cfg})");
    }

    for (name, _value) in env::vars() {
        if name.starts_with("DEP_FFMPEG_") {
            let cfg = name["DEP_FFMPEG_".len()..name.len()].to_lowercase();
            // FF_API_* availability flags are detected by ffmpeg-sys-the-third
            // and arrive here as dependency metadata. Register each detected
            // cfg before enabling it so rustc's check-cfg knows its provenance.
            println!("cargo:rustc-check-cfg=cfg({cfg})");
            println!("cargo:rustc-cfg={cfg}");
        }
    }
}
