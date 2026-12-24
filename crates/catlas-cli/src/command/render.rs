use std::{collections::HashSet, path::PathBuf, time};

use catlas_models::Section;
use clap::{Args, ValueEnum};
use image::RgbaImage;

use catlas_core::slippy;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Format {
    Gif,
    Png,
}

#[derive(Debug, Args)]
pub struct RenderOption {
    /// Output directory path
    #[arg(short, long, default_value = "./out/")]
    out: PathBuf,
    /// Output tile format
    #[arg(long, default_value = "gif", value_enum)]
    format: Format,
    /// Lowest Slippy zoom to generate (0-17)
    #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u8).range(0..=17))]
    min_zoom: u8,
    path: PathBuf,
}

pub fn render(option: RenderOption) {
    let region_renderer = catlas_core::WorldRenderer::new(option.path).unwrap();

    let format = match option.format {
        Format::Gif => image::ImageFormat::Gif,
        Format::Png => image::ImageFormat::Png,
    };
    let now = time::Instant::now();
    println!("Start rendering...");

    let mut tiles = HashSet::new();
    for render_result in region_renderer {
        let tile = (render_result.x, render_result.z);
        let mut img = RgbaImage::new(Section::SIZE as u32 * 32, Section::SIZE as u32 * 32);

        for (dot_color, pixel) in render_result.map.into_iter().zip(img.pixels_mut()) {
            *pixel = image::Rgba(dot_color.into());
        }

        if slippy::save(&option.out, format, slippy::MAX_ZOOM, tile, &img).unwrap() {
            tiles.insert(tile);
        }
    }

    slippy::generate_parents(&option.out, format, tiles, option.min_zoom).unwrap();
    println!("Render time: {:?}", now.elapsed());
}
