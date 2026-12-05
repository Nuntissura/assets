use handshake_embed_views as legacy;
use handshake_embed_views_core as model;

#[test]
fn core_models_and_interaction_feed_the_existing_adapter_directly() {
    let slideshow = model::slideshow_view::SlideshowViewState::new();
    let _: &legacy::slideshow_view::SlideshowViewState = &slideshow;
    let album = model::album_view::AlbumViewState::new();
    let _: &legacy::album_view::AlbumViewState = &album;
    let video = model::video_view::VideoViewState::new();
    let _: &legacy::video_view::VideoViewState = &video;
    let _: &dyn legacy::video_view::VideoPlayHandler =
        &model::video_view::InlineRevealPlayHandler;
    let _: legacy::video_view::VideoActivation = model::video_view::VideoActivation::default();

    let resolved = handshake_asset_resolver::ResolvedAsset {
        asset: handshake_asset_resolver::EmbedAssetMetadata {
            asset_id: "asset-1".to_owned(),
            workspace_id: "workspace-1".to_owned(),
            kind: "image".to_owned(),
            mime: "image/png".to_owned(),
            original_filename: Some("original.png".to_owned()),
            content_hash: String::new(),
            size_bytes: 4,
            width: Some(1),
            height: Some(1),
        },
        content_url: "http://example.invalid/content".to_owned(),
        thumbnail_url: "http://example.invalid/thumbnail".to_owned(),
        preview_url: "http://example.invalid/preview".to_owned(),
        poster_url: "http://example.invalid/poster".to_owned(),
    };
    let context = egui::Context::default();
    let mut cache = legacy::image_view::EmbedTextureCache::new();
    let _ = context.run(egui::RawInput::default(), |ctx| {
        let texture = cache.upload(
            ctx,
            "asset-1",
            egui::ColorImage::from_rgba_unmultiplied([1, 1], &[255, 0, 0, 255]),
        );
        egui::CentralPanel::default().show(ctx, |ui| {
            for (mode, clickable) in [
                (model::image_view::ImageInteraction::Clickable, true),
                (model::image_view::ImageInteraction::Static, false),
            ] {
                let same_type: legacy::image_view::ImageInteraction = mode;
                let response = legacy::image_view::render_image(
                    ui, &texture, &resolved, 40.0, same_type,
                );
                assert_eq!(response.sense.senses_click(), clickable);
                assert_eq!(response.rect.size(), egui::vec2(1.0, 1.0));
            }
        });
    });
}
