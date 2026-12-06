//! Vulkan 1.3 UI rendering through ash 0.38, with no ash type in a public contract. [`prepare`] produces immutable
//! whole-frame RGBA8 upload and draw requirements. [`borrowed::PassObjects`] takes host-owned device/resources and
//! records into the host's command buffer without creating image memory, submitting, waiting or presenting.
//! The host must authorize each use and retain all objects until actual retirement. Current scoped runtime proof
//! and remaining legacy/Host gates are recorded in WP-KUM-026; original Studio observations remain historical.
//!
//! Asset-local host proof only (HBR-HOST-001): the [`Owner`] is the transient owner of STU-ARC-024 behind a local
//! [`GpuClientPort`]-shaped trait, issuer `transient_asset_local`, never host acceptance. One device per process.
//! Panes are owner images; the [`Presenter`] copies a pane into a Win32 swapchain image with `vkCmdBlitImage`. The UI
//! pass ([`UiPass`], SMB-VK-UI-PASS-1) draws kumihimo-ui's display list into a pane with one graphics pipeline (dynamic
//! rendering, instanced quads) from offline SPIR-V (`shaders/`, built by `spv-build`, decision O3), with shelf-packed
//! glyph and icon pages ([`atlas`]); `tests/ui_pass.rs` compares it with the CPU painter. Debug builds enable VK_LAYER_KHRONOS_validation when the loader
//! lists it, with a VK_EXT_debug_utils messenger that counts errors and warnings ([`process_validation`]); receipts
//! carry [`Owner::validation`] (`on`, `absent` or `off` in release builds) and the counts. Legacy operation waits are
//! bounded, but a timeout retains pending staging and final legacy teardown can wait longer for actual completion
//! or observed device loss. This owned submission path is separate from the asynchronous host-borrowed interface.
//!
//! This package's runtime manifest depends only on ash and kumihimo-ui. The isolated `spv-build` workspace supplies
//! offline shader compilation. The resolved canonical Cargo graph remains a required runtime-preparation check.
#![deny(unsafe_op_in_unsafe_fn)]

pub mod atlas;
pub mod borrowed;
pub mod machine;
pub mod prepare;
mod owner;
mod present;
mod pipeline;
mod refusal;
pub mod ui;

pub use owner::{
    DeviceInfo, DeviceLease, FENCE_TIMEOUT_NS, GpuClientPort, Issuer, LayerReport, Owner, OwnerConfig, PANE_FORMAT,
    LoaderNote, PaneId, VALIDATION_LAYER, ValidationId, ValidationReport, is_expected_loader_note, process_validation,
};
pub use present::{
    ACQUIRE_TIMEOUT_NS, Capture, FrameOutcome, PresentCounters, Presenter, SWAPCHAIN_FORMAT, WindowHandles,
    WindowSignal, centred_region,
};
pub use refusal::{MAX_EXTENT, MAX_PIXELS, Refusal, rgba_len};
pub use ui::{UiFrame, UiLimits, UiPass, UiStats};

/// Self description for models and tooling.
pub const DESCRIPTOR: &str = r#"{"schema":"kumihimo.vulkan.descriptor@1","crate":"kumihimo-vulkan","source_lineage":{"studio_revision":"88b5500c90b212e2c13702b3732816f19a6b42c3","ui_revision":"12133fdfcf9ce0627d2c5915b3b0157b4a4f8452"},"validation":"See WP-KUM-026 for scoped CPU/borrowed GPU qualification and remaining legacy, platform and Host gates; this descriptor is not a runtime verdict","borrowed":{"prepare":"prepare::prepare_frame / prepare::prepare_plan","objects":"borrowed::PassObjects::create, record, destroy","public_boundary":"plain raw handles and metadata; unsafe caller supplies actual authorization and lifetime","ownership":"host device, image/buffer allocation, command buffer, queue, submit, present and retirement","record":"commands only, one-shot, no allocation or submit/wait/destroy","formats":"R8G8B8A8_UNORM target and complete per-pass RGBA8 sampled textures","layouts":"target ColorAttachment entry/exit; textures ShaderRead to TransferDst to ShaderRead","completion":"RecordedOnly never means submitted or completed; retain every object through actual may_release","destruction":"explicit same-generation authorized retirement; no GPU-owning Drop"},"legacy":{"api":"Owner, UiPass, Presenter and GpuClientPort preserved","issuer":"transient_asset_local; never Host acceptance","pages":"glyph R8 and icon R8G8","timeout":"operation refusal retains pending resources; final owned teardown may wait beyond the operation timeout"},"shader":"checked-in SPIR-V 1.6 from shaders/ui.wgsl; isolated spv-build uses naga 27.0.3","blend":"over in encoded UNORM space","image_limits":{"drawn_images":256,"distinct_visible_lookups":4096,"lookup_overflow":"whole-frame ui_resource_limit refusal"},"refusals":["vulkan_unavailable","api_below_baseline","no_suitable_device","cpu_device_refused","owner_already_open","extension_missing","out_of_memory","device_lost","fence_timeout","surface_unsupported","surface_unrecoverable","swapchain_format_unsupported","swapchain_usage_unsupported","invalid_extent","invalid_pane","invalid_buffer","invalid_window","feature_missing","format_unsupported","ui_pass_limit","ui_resource_limit","vk_error"],"runtime_manifest_dependencies":["ash","kumihimo-ui"],"host_adoption":"separate actual OwnerImage/Recording/readback/claim-retirement proof; no production device authorization supplied"}"#;
