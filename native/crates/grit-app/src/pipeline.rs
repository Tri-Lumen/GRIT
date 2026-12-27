//! One frame: source effects -> dither -> geometry overlay.

use grit_fx::FxSettings;
use grit_geom::{Analysis, AnalysisSettings, AudioLevels, GeomSettings};
use grit_types::Image;

#[derive(Clone, PartialEq)]
pub struct Job {
    pub core: grit_core::Settings,
    pub dither: bool,
    pub fx: FxSettings,
    pub geom: GeomSettings,
    pub overlay: bool,
    /// Use the compute path where it supports the settings.
    pub use_gpu: bool,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            core: Default::default(),
            dither: false,
            fx: Default::default(),
            geom: Default::default(),
            overlay: true,
            use_gpu: true,
        }
    }
}

/// Analysis is the expensive, time-independent step, so it is kept between frames.
#[derive(Default)]
pub struct Renderer {
    cache: Option<(Key, Analysis)>,
    /// Created on first use; `Some(None)` means no hardware adapter.
    gpu: Option<Option<grit_gpu::Gpu>>,
    /// Whether the last frame's dither pass ran on the GPU.
    pub used_gpu: bool,
}

#[derive(PartialEq)]
struct Key {
    source: u64,
    size: (u32, u32),
    seed: u64,
    analysis: AnalysisSettings,
}

impl Renderer {
    /// `source_id` must change whenever `src` does.
    pub fn render(&mut self, src: &Image, source_id: u64, job: &Job, time: f32, audio: AudioLevels) -> Image {
        let treated = grit_fx::apply(src, &job.fx, time);
        // Upscaling is by a whole number only, so cells stay square and crisp.
        self.used_gpu = false;
        let base = if job.dither {
            let accelerated = if job.use_gpu {
                // a software adapter is slower than the CPU path, so it is not used
                let gpu = self.gpu.get_or_insert_with(|| grit_gpu::Gpu::new().filter(|g| !g.is_software()));
                gpu.as_ref().and_then(|g| g.process(&treated, &job.core))
            } else {
                None
            };
            self.used_gpu = accelerated.is_some();
            let small = accelerated.unwrap_or_else(|| grit_core::process(&treated, &job.core));
            let cell = match job.core.mode {
                grit_core::Mode::Dither => job.core.cell,
                grit_core::Mode::Image => job.core.imgpx,
            };
            let max = 8192 / small.width.max(small.height).max(1);
            grit_core::upscale_nearest(&small, (cell.max(1.0) as u32).min(max.max(1)))
        } else {
            treated
        };
        if !job.overlay {
            return base;
        }
        let key = Key {
            source: source_id,
            size: (base.width, base.height),
            seed: job.geom.seed,
            analysis: job.geom.analysis.clone(),
        };
        if self.cache.as_ref().is_none_or(|(k, _)| *k != key) {
            // analyse the untouched source, not the dither pattern
            let at_size = grit_core::resize(src, base.width, base.height);
            self.cache = Some((key, grit_geom::analyze(&at_size, &job.geom)));
        }
        let analysis = &self.cache.as_ref().expect("filled above").1;
        let layers = grit_geom::layers(analysis, &job.geom, time, audio);
        grit_geom::composite(&base, &layers, 1.0)
    }

    pub fn svg(&mut self, src: &Image, job: &Job, time: f32) -> String {
        let a = grit_geom::analyze(src, &job.geom);
        let layers = grit_geom::layers(&a, &job.geom, time, AudioLevels::default());
        grit_geom::to_svg(&layers, src.width, src.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_stages_together_and_gpu_setting_does_not_change_pixels() {
        let src = crate::source::test_card();
        let mut job = Job { dither: true, ..Job::default() };
        job.core.algo = "ord:bayer8".into();
        job.core.palette = "gameboy".into();
        job.fx.curtain.enabled = true;
        job.fx.scanlines.strength = 0.3;
        job.geom.anchors.style.enabled = true;
        job.geom.chain.style.enabled = true;
        let mut r = Renderer::default();
        let a = r.render(&src, 1, &job, 0.0, AudioLevels::default());
        job.use_gpu = false;
        let b = r.render(&src, 1, &job, 0.0, AudioLevels::default());
        assert_eq!((a.width, a.height), (640, 480));
        assert!(a == b);
        job.overlay = false;
        assert!(r.render(&src, 1, &job, 0.0, AudioLevels::default()) != b);
        if let Ok(out) = std::env::var("GRIT_SAMPLE") {
            crate::source::save_png(std::path::Path::new(&out), &b).unwrap();
        }
    }
}
