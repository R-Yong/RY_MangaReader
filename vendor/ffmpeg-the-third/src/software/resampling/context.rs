use std::ptr;

use super::Delay;
use crate::ffi::*;
use crate::util::format;
use crate::Dictionary;
use crate::{frame, Error};
#[cfg(not(ffmpeg_7_0))]
use crate::ChannelLayoutMask;
use libc::c_int;
use std::ffi::c_void;

#[cfg(ffmpeg_5_1)]
use crate::ChannelLayout;

#[derive(Eq, PartialEq, Clone)]
pub struct Definition {
    pub format: format::Sample,
    /// Owned native FFmpeg channel layout on FFmpeg 7.
    #[cfg(ffmpeg_7_0)]
    pub channel_layout: AvChannelLayoutOwner,
    #[cfg(not(ffmpeg_7_0))]
    pub channel_layout: ChannelLayoutMask,
    pub rate: u32,
}

pub struct Context {
    ptr: *mut SwrContext,

    input: Definition,
    output: Definition,
}

unsafe impl Send for Context {}

/// Owns a not-yet-transferred SwrContext and frees it on every early return.
struct SwrContextGuard(*mut SwrContext);
impl SwrContextGuard {
    fn take(&mut self) -> *mut SwrContext {
        std::mem::replace(&mut self.0, ptr::null_mut())
    }
}
impl Drop for SwrContextGuard {
    fn drop(&mut self) {
        unsafe { swr_free(&mut self.0) }
    }
}

#[cfg(ffmpeg_7_0)]
struct AvChannelLayoutGuard(AVChannelLayout);
#[cfg(ffmpeg_7_0)]
impl AvChannelLayoutGuard {
    fn take(&mut self) -> AVChannelLayout {
        std::mem::replace(&mut self.0, AVChannelLayout::empty())
    }
}
#[cfg(ffmpeg_7_0)]
impl Drop for AvChannelLayoutGuard {
    fn drop(&mut self) {
        unsafe { av_channel_layout_uninit(&mut self.0) }
    }
}

#[cfg(ffmpeg_7_0)]
#[derive(Debug)]
pub struct AvChannelLayoutOwner(AVChannelLayout);

#[cfg(ffmpeg_7_0)]
impl AvChannelLayoutOwner {
    fn copy_from(layout: &AVChannelLayout) -> Result<Self, Error> {
        let mut owned = AVChannelLayout::empty();
        let result = unsafe { av_channel_layout_copy(&mut owned, layout) };
        if result < 0 {
            return Err(Error::from(result));
        }
        Ok(Self(owned))
    }

    fn as_ptr(&self) -> *const AVChannelLayout {
        &self.0
    }

    /// Describe the preserved native layout for diagnostics.
    pub fn description(&self) -> String {
        ChannelLayout::from(&self.0).description()
    }

    /// Return the channel count without changing the stored layout.
    pub fn channels(&self) -> u32 {
        self.0.nb_channels as u32
    }
}

#[cfg(ffmpeg_7_0)]
impl Clone for AvChannelLayoutOwner {
    fn clone(&self) -> Self {
        Self::copy_from(&self.0).expect("copying an owned channel layout should succeed")
    }
}

#[cfg(ffmpeg_7_0)]
impl PartialEq for AvChannelLayoutOwner {
    fn eq(&self, other: &Self) -> bool {
        unsafe { av_channel_layout_compare(&self.0, &other.0) == 0 }
    }
}

#[cfg(ffmpeg_7_0)]
impl Eq for AvChannelLayoutOwner {}

#[cfg(ffmpeg_7_0)]
impl Drop for AvChannelLayoutOwner {
    fn drop(&mut self) {
        unsafe { av_channel_layout_uninit(&mut self.0) }
    }
}

#[cfg(ffmpeg_7_0)]
fn set_output_layout(output: &mut frame::Audio, layout: &AvChannelLayoutOwner) -> Result<(), Error> {
    let mut new_layout = AvChannelLayoutGuard(AVChannelLayout::empty());
    let result = unsafe { av_channel_layout_copy(&mut new_layout.0, layout.as_ptr()) };
    if result < 0 {
        // FFmpeg copies the source struct before allocating a Custom map. On
        // allocation failure, the destination may still alias the source map;
        // uninit would then free memory owned by `layout`. The failed
        // allocation produced no independently-owned map, so disarm the guard.
        new_layout.0 = AVChannelLayout::empty();
        return Err(Error::from(result));
    }

    // Transfer the copied layout into the frame, then let the guard release the
    // frame's former layout. The guard is emptied before the transfer, so each
    // native layout has exactly one owner throughout.
    let replacement = new_layout.take();
    let previous = unsafe { ptr::replace(&mut (*output.as_mut_ptr()).ch_layout, replacement) };
    new_layout.0 = previous;
    Ok(())
}
#[cfg(ffmpeg_7_0)]
type DefinitionChannelLayout = AvChannelLayoutOwner;
#[cfg(not(ffmpeg_7_0))]
type DefinitionChannelLayout = ChannelLayoutMask;
#[cfg(ffmpeg_7_0)]
fn definition_layout(layout: &ChannelLayout<'_>) -> Result<DefinitionChannelLayout, Error> {
    DefinitionChannelLayout::copy_from(unsafe { &*layout.as_ptr() })
}
#[cfg(not(ffmpeg_7_0))]
fn definition_layout(layout: &ChannelLayout<'_>) -> Result<DefinitionChannelLayout, Error> {
    layout.mask().ok_or(Error::InvalidData)
}

impl Context {
    #[doc(hidden)]
    pub unsafe fn as_ptr(&self) -> *const SwrContext {
        self.ptr as *const _
    }

    #[doc(hidden)]
    pub unsafe fn as_mut_ptr(&mut self) -> *mut SwrContext {
        self.ptr
    }
}

impl Context {
    /// Create a resampler with the given definitions.
    #[cfg(not(ffmpeg_7_0))]
    pub fn get(
        src_format: format::Sample,
        src_channel_layout: ChannelLayoutMask,
        src_rate: u32,
        dst_format: format::Sample,
        dst_channel_layout: ChannelLayoutMask,
        dst_rate: u32,
    ) -> Result<Self, Error> {
        Self::get_with(
            src_format,
            src_channel_layout,
            src_rate,
            dst_format,
            dst_channel_layout,
            dst_rate,
            Dictionary::new(),
        )
    }

    /// Create a resampler with the given definitions and custom options dictionary.
    #[cfg(not(ffmpeg_7_0))]
    pub fn get_with(
        src_format: format::Sample,
        src_channel_layout: ChannelLayoutMask,
        src_rate: u32,
        dst_format: format::Sample,
        dst_channel_layout: ChannelLayoutMask,
        dst_rate: u32,
        options: Dictionary,
    ) -> Result<Self, Error> {
        unsafe {
            let mut context = SwrContextGuard(swr_alloc_set_opts(
                ptr::null_mut(),
                dst_channel_layout.bits() as i64,
                dst_format.into(),
                dst_rate as c_int,
                src_channel_layout.bits() as i64,
                src_format.into(),
                src_rate as c_int,
                0,
                ptr::null_mut(),
            ));
            if context.0.is_null() {
                return Err(Error::InvalidData);
            }

            let mut opts = options.disown();
            let res = av_opt_set_dict(context.0 as *mut c_void, &mut opts);
            Dictionary::own(opts);
            if res != 0 {
                return Err(Error::from(res));
            }

            let res = swr_init(context.0);
            if res < 0 {
                return Err(Error::from(res));
            }

            Ok(Context {
                ptr: context.take(),
                input: Definition {
                    format: src_format,
                    channel_layout: src_channel_layout,
                    rate: src_rate,
                },
                output: Definition {
                    format: dst_format,
                    channel_layout: dst_channel_layout,
                    rate: dst_rate,
                },
            })
        }
    }

    /// Create a resampler with the given definitions.
    #[cfg(ffmpeg_5_1)]
    pub fn get2(
        src_format: format::Sample,
        src_channel_layout: ChannelLayout,
        src_rate: u32,
        dst_format: format::Sample,
        dst_channel_layout: ChannelLayout,
        dst_rate: u32,
    ) -> Result<Self, Error> {
        Self::get_with2(
            src_format,
            src_channel_layout,
            src_rate,
            dst_format,
            dst_channel_layout,
            dst_rate,
            Dictionary::new(),
        )
    }

    /// Create a resampler with the given definitions and custom options dictionary.
    #[cfg(ffmpeg_5_1)]
    pub fn get_with2(
        src_format: format::Sample,
        src_channel_layout: ChannelLayout,
        src_rate: u32,
        dst_format: format::Sample,
        dst_channel_layout: ChannelLayout,
        dst_rate: u32,
        options: Dictionary,
    ) -> Result<Self, Error> {
        unsafe {
            let mut context_ptr = ptr::null_mut();
            let res = swr_alloc_set_opts2(
                ptr::addr_of_mut!(context_ptr),
                dst_channel_layout.as_ptr() as _,
                dst_format.into(),
                dst_rate as c_int,
                src_channel_layout.as_ptr() as _,
                src_format.into(),
                src_rate as c_int,
                0,
                ptr::null_mut(),
            );
            let mut context = SwrContextGuard(context_ptr);
            if res < 0 {
                return Err(Error::from(res));
            }
            if context.0.is_null() {
                return Err(Error::InvalidData);
            }

            let mut opts = options.disown();
            let res = av_opt_set_dict(context.0 as *mut c_void, &mut opts);
            Dictionary::own(opts);
            if res != 0 {
                return Err(Error::from(res));
            }

            let res = swr_init(context.0);
            if res < 0 {
                return Err(Error::from(res));
            }

            let input_layout = definition_layout(&src_channel_layout)?;
            let output_layout = definition_layout(&dst_channel_layout)?;
            Ok(Context {
                ptr: context.take(),
                input: Definition {
                    format: src_format,
                    channel_layout: input_layout,
                    rate: src_rate,
                },
                output: Definition {
                    format: dst_format,
                    channel_layout: output_layout,
                    rate: dst_rate,
                },
            })
        }
    }

    /// Get the input definition.
    pub fn input(&self) -> &Definition {
        &self.input
    }

    /// Get the output definition.
    pub fn output(&self) -> &Definition {
        &self.output
    }

    /// Get the remaining delay.
    pub fn delay(&self) -> Option<Delay> {
        unsafe {
            match swr_get_delay(self.as_ptr() as *mut _, 1) {
                0 => None,
                _ => Some(Delay::from(self)),
            }
        }
    }

    /// Convert using the raw swresample API on FFmpeg 7. `swr_init()` may
    /// canonicalize an unspecified native layout internally; `swr_convert_frame()`
    /// then rejects the original (still unspecified) frame layout as changed.
    /// Here we validate the original frame against our owned definition and pass
    /// its untouched planes to `swr_convert()`, which does not repeat that
    /// metadata comparison.
    #[cfg(ffmpeg_7_0)]
    fn convert_frame(
        &mut self,
        input: Option<&frame::Audio>,
        output: &mut frame::Audio,
    ) -> Result<(), Error> {
        if let Some(input) = input {
            let input_layout = input.ch_layout();
            let layout_matches = unsafe {
                av_channel_layout_compare(
                    input_layout.as_ptr(),
                    self.input.channel_layout.as_ptr(),
                ) == 0
            };
            if input.format() != self.input.format
                || input.rate() != self.input.rate
                || !layout_matches
            {
                return Err(Error::InputChanged);
            }
        }

        // Preserve the public API's output-change check for caller-provided
        // frames before replacing their buffers.
        if !unsafe { output.is_empty() } {
            let output_layout = output.ch_layout();
            let layout_matches = unsafe {
                av_channel_layout_compare(
                    output_layout.as_ptr(),
                    self.output.channel_layout.as_ptr(),
                ) == 0
            };
            if output.format() != self.output.format
                || output.rate() != self.output.rate
                || !layout_matches
            {
                return Err(Error::OutputChanged);
            }
        }

        let input_samples = input.map_or(0, |frame| frame.samples() as c_int);
        let capacity = unsafe { swr_get_out_samples(self.ptr, input_samples) };
        if capacity < 0 {
            return Err(Error::from(capacity));
        }

        // Rebuild the output frame at the capacity reported by libswresample.
        // av_frame_unref() releases its previous buffer and native layout.
        unsafe { av_frame_unref(output.as_mut_ptr()) };
        output.set_format(self.output.format);
        output.set_rate(self.output.rate);
        output.set_samples(capacity as usize);
        set_output_layout(output, &self.output.channel_layout)?;
        if capacity == 0 {
            return Ok(());
        }
        let allocation = unsafe { av_frame_get_buffer(output.as_mut_ptr(), 0) };
        if allocation < 0 {
            return Err(Error::from(allocation));
        }

        let output_data = unsafe { (*output.as_mut_ptr()).extended_data };
        let input_data = input.map_or(ptr::null_mut(), |frame| unsafe {
            (*frame.as_ptr()).extended_data as *mut *const u8
        });
        let converted = unsafe {
            swr_convert(
                self.ptr,
                output_data,
                capacity,
                input_data,
                input_samples,
            )
        };
        if converted < 0 {
            output.set_samples(0);
            return Err(Error::from(converted));
        }

        output.set_samples(converted as usize);
        Ok(())
    }

    /// Run the resampler from the given input to the given output.
    ///
    /// When there are internal frames to process it will return `Ok(Some(Delay { .. }))`.
    pub fn run(
        &mut self,
        input: &frame::Audio,
        output: &mut frame::Audio,
    ) -> Result<Option<Delay>, Error> {
        #[cfg(ffmpeg_7_0)]
        {
            self.convert_frame(Some(input), output)?;
            return Ok(self.delay());
        }

        #[cfg(not(ffmpeg_7_0))]
        {
        // SAFETY: Audio owns a valid AVFrame; wrapping an invalid pointer is
        // itself unsafe and remains the caller's responsibility.
        if unsafe { output.is_empty() } {
            output.set_format(self.output.format);
            #[cfg(ffmpeg_7_0)]
            set_output_layout(output, &self.output.channel_layout)?;

            // FFmpeg 7 以前的路徑（CI 的 Ubuntu 系統 FFmpeg 6.1 會走到）：
            // `Audio::alloc` 是 unsafe fn，上游原本就包在 unsafe 區塊內，本地修改縮小 unsafe 範圍時漏掉了。
            // SAFETY: output 是空的 AVFrame（上面已確認 data[0] 為 null），由 av_frame_get_buffer 配置緩衝區。
            #[cfg(not(ffmpeg_7_0))]
            unsafe {
                output.alloc(
                    self.output.format,
                    input.samples(),
                    self.output.channel_layout,
                );
            }
        }
        unsafe {
            (*output.as_mut_ptr()).sample_rate = self.output.rate as i32;
            match swr_convert_frame(self.as_mut_ptr(), output.as_mut_ptr(), input.as_ptr()) {
                0 => Ok(self.delay()),

                e => Err(Error::from(e)),
            }
        }
        }
    }

    /// Convert one of the remaining internal frames.
    ///
    /// When there are no more internal frames `Ok(None)` will be returned.
    pub fn flush(&mut self, output: &mut frame::Audio) -> Result<Option<Delay>, Error> {
        #[cfg(ffmpeg_7_0)]
        {
            self.convert_frame(None, output)?;
            return Ok(self.delay());
        }

        #[cfg(not(ffmpeg_7_0))]
        {
        // SAFETY: Audio owns a valid AVFrame; wrapping an invalid pointer is
        // itself unsafe and remains the caller's responsibility.
        if unsafe { output.is_empty() } {
            output.set_format(self.output.format);
            #[cfg(ffmpeg_7_0)]
            set_output_layout(output, &self.output.channel_layout)?;

            #[cfg(not(ffmpeg_7_0))]
            output.set_channel_layout(self.output.channel_layout);
        }
        unsafe {
            (*output.as_mut_ptr()).sample_rate = self.output.rate as i32;
            match swr_convert_frame(self.as_mut_ptr(), output.as_mut_ptr(), ptr::null()) {
                0 => Ok(self.delay()),

                e => Err(Error::from(e)),
            }
        }
        }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        unsafe {
            swr_free(&mut self.as_mut_ptr());
        }
    }
}
#[cfg(all(test, ffmpeg_7_0))]
mod tests {
    use super::*;
    use crate::ChannelLayout;

    fn audio_frame(description: &str, samples: usize, rate: u32) -> frame::Audio {
        let mut audio = frame::Audio::empty();
        audio.set_format(format::Sample::F32(format::sample::Type::Packed));
        audio.set_samples(samples);
        audio.set_rate(rate);
        audio.set_ch_layout(ChannelLayout::from_string(description).expect("valid channel layout"));
        unsafe {
            assert_eq!(av_frame_get_buffer(audio.as_mut_ptr(), 0), 0);
        }
        for plane in 0..audio.planes() {
            audio.data_mut(plane).fill(0);
        }
        audio
    }

    #[test]
    fn ffmpeg7_layout_descriptions_round_trip_and_run_flush() {
        crate::init().expect("initialize FFmpeg");
        // Standard stereo and surround, unspecified channel count, named custom
        // channel map, and first-order ambisonics.
        for description in ["stereo", "5.1", "4C", "FL@Left+FR@Right", "ambisonic 1"] {
            let input = audio_frame(description, 256, 44_100);
            let output_layout = audio_frame(description, 16, 48_000);
            let input_layout = input.ch_layout();
            let destination_layout = output_layout.ch_layout();
            let stored = definition_layout(&input_layout).expect("store full layout");
            let copied = stored.clone();
            assert_eq!(unsafe { av_channel_layout_compare(stored.as_ptr(), copied.as_ptr()) }, 0);

            let mut context = Context::get2(
                input.format(),
                input_layout,
                input.rate(),
                output_layout.format(),
                destination_layout,
                output_layout.rate(),
            )
            .expect("initialize resampler");

            let mut output = frame::Audio::empty();
            context.run(&input, &mut output).expect("resample frame");
            assert_eq!(output.format(), context.output().format, "{description}");
            assert_eq!(output.rate(), context.output().rate, "{description}");
            assert_eq!(unsafe {
                av_channel_layout_compare(
                    output.ch_layout().as_ptr(),
                    context.output().channel_layout.as_ptr(),
                )
            }, 0, "{description}");

            let mut tail = frame::Audio::empty();
            context.flush(&mut tail).expect("flush resampler");
            assert_eq!(tail.format(), context.output().format, "{description}");
            assert_eq!(tail.rate(), context.output().rate, "{description}");
            assert_eq!(unsafe {
                av_channel_layout_compare(
                    tail.ch_layout().as_ptr(),
                    context.output().channel_layout.as_ptr(),
                )
            }, 0, "{description}");
        }
    }

    #[test]
    fn failed_initialization_returns_error_with_guarded_context() {
        crate::init().expect("initialize FFmpeg");
        let layout = audio_frame("stereo", 16, 48_000);
        let result = Context::get2(
            format::Sample::None,
            layout.ch_layout(),
            48_000,
            format::Sample::None,
            layout.ch_layout(),
            48_000,
        );
        assert!(result.is_err());
    }

    #[test]
    fn legacy_mask_constructor_keeps_stereo_definition() {
        crate::init().expect("initialize FFmpeg");
        let context = Context::get2(
            format::Sample::F32(format::sample::Type::Packed),
            ChannelLayout::STEREO,
            48_000,
            format::Sample::F32(format::sample::Type::Packed),
            ChannelLayout::STEREO,
            48_000,
        )
        .expect("initialize stereo resampler");
        assert_eq!(
            unsafe {
                av_channel_layout_compare(
                    context.output().channel_layout.as_ptr(),
                    ChannelLayout::STEREO.as_ptr(),
                )
            },
            0
        );
        let _ = ChannelLayoutMask::STEREO;
    }
}
