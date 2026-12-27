use std::{path::PathBuf, time};

use clap::{Args, ValueEnum};

use catlas_core::{slippy, world_renderer::render_world_parallel};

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
    /// Number of worker threads (defaults to logical CPU count)
    #[arg(short = 'j', long, value_parser = clap::value_parser!(usize))]
    threads: Option<usize>,
    path: PathBuf,
}

pub fn render(option: RenderOption) {
    let format = match option.format {
        Format::Gif => image::ImageFormat::Gif,
        Format::Png => image::ImageFormat::Png,
    };
    let now = time::Instant::now();
    println!("Start rendering...");

    render_world_parallel(
        &option.path,
        &option.out,
        format,
        option.min_zoom,
        option.threads,
    )
    .unwrap();

    std::fs::create_dir_all(&option.out).unwrap();
    let tmp = option.out.join("world.json.tmp");
    std::fs::write(&tmp, world_config(format, option.min_zoom).to_string()).unwrap();
    std::fs::rename(tmp, option.out.join("world.json")).unwrap();
    println!("Render time: {:?}", now.elapsed());
}

fn world_config(format: image::ImageFormat, min: u8) -> serde_json::Value {
    serde_json::json!({"version":1,"tiles":{
        "path": format!("{{z}}/{{x}}/{{y}}.{}",format.extensions_str()[0]),
        "size":slippy::SIZE,"minZoom":min,"maxZoom":slippy::MAX_ZOOM
    }})
}

#[test]
fn world_config_matches_tiles() {
    assert_eq!(
        world_config(image::ImageFormat::Gif, 8),
        serde_json::from_str::<serde_json::Value>(include_str!("../../../../fixtures/world.json"))
            .unwrap()
    );
    let png = world_config(image::ImageFormat::Png, 17);
    assert_eq!(png["tiles"]["path"], "{z}/{x}/{y}.png");
    assert_eq!(png["tiles"]["minZoom"], 17);
}
