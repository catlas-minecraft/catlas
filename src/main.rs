mod command;

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct CatlasCli {
    #[command(subcommand)]
    subcommand: SubCommands,
}

#[derive(Subcommand, Debug)]
enum SubCommands {
    Render(command::render::RenderOption),
}

fn main() {
    let args = CatlasCli::parse();
    match args.subcommand {
        SubCommands::Render(option) => command::render::render(option),
    }
}
