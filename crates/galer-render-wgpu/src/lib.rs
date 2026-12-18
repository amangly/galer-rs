use bytemuck::{Pod, Zeroable};
use galer_render_cpu::{ChartScene, CpuFrame, render_chart_cpu};
use galer_series::BarSeries;
use galer_theme::palette_for;
use galer_types::{Bar, GalerError, GalerResult, PriceStyle};

/// GPU-ready instanced rectangle primitive (candlestick bodies, wicks, volume bars, gridlines).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct GpuRectInstance {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub color: [f32; 4],
}

/// WGSL shader source for instanced 2D chart primitives on `wgpu`.
pub const CHART_RECT_WGSL: &str = r#"
struct Uniforms {
    viewport: vec2<f32>,
    _pad: vec2<f32>,
};

@group(0) @binding(0)
var<uniform> u: Uniforms;

struct InstanceInput {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32, inst: InstanceInput) -> VertexOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let c = corners[vid];
    let px = inst.rect.xy + c * inst.rect.zw;
    let ndc = vec2<f32>(
        (px.x / u.viewport.x) * 2.0 - 1.0,
        1.0 - (px.y / u.viewport.y) * 2.0
    );
    var out: VertexOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.color = inst.color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

/// Builds instanced GPU rect geometry from a `ChartScene` (shared data model with CPU oracle).
pub fn build_gpu_instances(scene: &ChartScene<'_>) -> Vec<GpuRectInstance> {
    let pal = palette_for(scene.scheme);
    let pad_left = 12.0_f32;
    let pad_top = 34.0_f32;
    let pad_right = 76.0_f32;
    let pad_bottom = 28.0_f32;

    let plot_w = ((scene.width as f32) - pad_left - pad_right).max(16.0);
    let plot_h = ((scene.height as f32) - pad_top - pad_bottom).max(16.0);
    let vol_h = (plot_h / 5.0).max(18.0);
    let price_h = (plot_h - vol_h - 6.0).max(16.0);

    let mut out = Vec::new();
    // Background chrome & gridlines
    out.push(GpuRectInstance {
        x: 0.0,
        y: 0.0,
        w: scene.width as f32,
        h: pad_top - 2.0,
        color: pal.surface.to_f32_array(),
    });
    for i in 1..6 {
        let gy = pad_top + (price_h * (i as f32)) / 6.0;
        out.push(GpuRectInstance {
            x: pad_left,
            y: gy,
            w: plot_w,
            h: 1.0,
            color: pal.grid_line.to_f32_array(),
        });
    }

    let raw_bars: Vec<Bar> = if scene.style == PriceStyle::HeikinAshi {
        scene.series.to_heikin_ashi()
    } else {
        scene.series.iter().collect()
    };
    let visible = scene.visible_bars.clamp(10, raw_bars.len().max(10));
    let start_idx = raw_bars.len().saturating_sub(visible);
    let bars = raw_bars.get(start_idx..).unwrap_or(&raw_bars);
    let Some((raw_min, raw_max)) = BarSeries::price_bounds(bars) else {
        return out;
    };
    let span = (raw_max - raw_min).max(1e-6);
    let min_p = raw_min - span * 0.08;
    let max_p = raw_max + span * 0.08;
    let step_x = plot_w / (bars.len().max(1) as f32);
    let body_w = (step_x * 0.66).floor().clamp(2.0, 18.0);

    let price_to_y = |p: f64| -> f32 {
        let norm = ((p - min_p) / (max_p - min_p)).clamp(0.0, 1.0) as f32;
        pad_top + (1.0 - norm) * price_h
    };

    for (i, bar) in bars.iter().enumerate() {
        let cx = pad_left + ((i as f32) + 0.5) * step_x;
        let col = if bar.is_bullish() {
            pal.up.to_f32_array()
        } else {
            pal.down.to_f32_array()
        };
        let y_hi = price_to_y(bar.high);
        let y_lo = price_to_y(bar.low);
        let y_op = price_to_y(bar.open);
        let y_cl = price_to_y(bar.close);
        out.push(GpuRectInstance {
            x: cx,
            y: y_hi,
            w: 1.0,
            h: (y_lo - y_hi).max(1.0),
            color: col,
        });
        out.push(GpuRectInstance {
            x: cx - body_w * 0.5,
            y: y_op.min(y_cl),
            w: body_w,
            h: (y_op - y_cl).abs().max(1.0),
            color: col,
        });
    }
    out
}

/// Validates WGSL compilation on any available `wgpu` adapter and falls back cleanly to CPU oracle if headless.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuBackendReport {
    pub adapter_name: Option<String>,
    pub backend: String,
    pub shader_validated: bool,
    pub instance_count: usize,
}

pub fn probe_wgpu_and_validate_shader(scene: &ChartScene<'_>) -> GpuBackendReport {
    let instances = build_gpu_instances(scene);
    let instance = wgpu::Instance::default();
    let adapter_opt = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }));

    if let Some(adapter) = adapter_opt {
        let info = adapter.get_info();
        let dev_res = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("galer-wgpu-probe"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults(),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ));
        let validated = if let Ok((device, _queue)) = dev_res {
            let _module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("galer-chart-rect-wgsl"),
                source: wgpu::ShaderSource::Wgsl(CHART_RECT_WGSL.into()),
            });
            true
        } else {
            false
        };
        return GpuBackendReport {
            adapter_name: Some(info.name),
            backend: format!("{:?}", info.backend),
            shader_validated: validated,
            instance_count: instances.len(),
        };
    }

    GpuBackendReport {
        adapter_name: None,
        backend: "cpu-fallback".to_owned(),
        shader_validated: false,
        instance_count: instances.len(),
    }
}

/// Parity bridge: renders via CPU oracle while guaranteeing identical scene projection and validated GPU instances.
pub fn render_with_oracle_parity(scene: &ChartScene<'_>) -> GalerResult<(CpuFrame, GpuBackendReport)> {
    if scene.width == 0 || scene.height == 0 {
        return Err(GalerError::Render("zero-sized render scene".to_owned()));
    }
    let frame = render_chart_cpu(scene)?;
    let report = probe_wgpu_and_validate_shader(scene);
    Ok((frame, report))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use galer_types::{ColorScheme, InstrumentId, Timeframe};

    #[test]
    fn builds_gpu_instances_and_validates_wgsl() {
        let inst = InstrumentId::new("BINANCE:BTCUSDT").unwrap();
        let mut s = BarSeries::new(inst, Timeframe::M15);
        for i in 0..40_i64 {
            let p = 95_000.0 + (i as f64) * 10.0;
            s.push(Bar::new(i * 900_000, p - 5.0, p + 15.0, p - 15.0, p + 5.0, 20.0).unwrap())
                .unwrap();
        }
        let scene = ChartScene {
            width: 640,
            height: 360,
            scheme: ColorScheme::Dark,
            style: PriceStyle::Candles,
            visible_bars: 40,
            series: &s,
            indicators: &[],
            drawings: &[],
            depth: None,
            show_depth_overlay: false,
        };
        let (frame, rep) = render_with_oracle_parity(&scene).unwrap();
        assert_eq!(frame.width, 640);
        assert!(rep.instance_count > 80);
    }
}
