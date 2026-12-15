//! The device limits every native GPU host requests.

/// What a host passes as `required_limits` for the adapter whose limits are
/// `adapter`: the WebGPU defaults when the adapter meets them, else the
/// downlevel defaults, either way with the adapter's own texture sizes.
///
/// The engine itself draws within the downlevel defaults, but a
/// `graphics` drawer runs its own pipelines on this same device
/// ([`crate::GraphicsFrame::device`]). vello, which canvas-vello's drawer
/// uses, binds 7 storage buffers in one compute stage; the downlevel
/// defaults allow 4, and its shader init panicked on such a device. A
/// drawer checks [`meets_webgpu_defaults`] before building its pipelines.
pub fn device_limits(adapter: &wgpu::Limits) -> wgpu::Limits {
    let base = if meets_webgpu_defaults(adapter) {
        wgpu::Limits::default()
    } else {
        wgpu::Limits::downlevel_defaults()
    };
    base.using_resolution(adapter.clone())
}

/// Whether `limits` (an adapter's, or a device's) reach the WebGPU defaults,
/// texture sizes aside (those vary by device and are the adapter's own).
pub fn meets_webgpu_defaults(limits: &wgpu::Limits) -> bool {
    wgpu::Limits::default().using_resolution(limits.clone()).check_limits(limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capable_adapter_gets_the_webgpu_defaults_with_its_texture_sizes() {
        let adapter = wgpu::Limits { max_texture_dimension_2d: 16384, ..wgpu::Limits::default() };
        let got = device_limits(&adapter);
        assert_eq!(got.max_storage_buffers_per_shader_stage, wgpu::Limits::default().max_storage_buffers_per_shader_stage);
        assert_eq!(got.max_texture_dimension_2d, 16384);
        assert!(meets_webgpu_defaults(&got));
    }

    /// The downlevel defaults (4 storage buffers per stage) are what every
    /// native host requested, which vello's shader init can't run on.
    #[test]
    fn regression_downlevel_adapter_keeps_downlevel_limits() {
        let adapter = wgpu::Limits::downlevel_defaults();
        let got = device_limits(&adapter);
        assert_eq!(got.max_storage_buffers_per_shader_stage, 4);
        assert!(!meets_webgpu_defaults(&got));
    }
}
