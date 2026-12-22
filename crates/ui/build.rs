use slint_build::{CompilerConfiguration, DefaultTranslationContext, EmbedResourcesKind};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        .with_edition((1, 19))
        .embed_resources(EmbedResourcesKind::EmbedFiles)
        // The same words mean the same thing everywhere in this app.
        .with_default_translation_context(DefaultTranslationContext::None)
        .with_bundled_translations("lang");
    slint_build::compile_with_config("slint/app.slint", config)?;
    Ok(())
}
