mod chart;
mod cli;
mod dither;
mod input;
mod job;
mod palette;
mod setup;
mod stripe;

fn main() -> anyhow::Result<()> {
    match cli::parse() {
        cli::Command::Print(job) => job::run(job),
        cli::Command::TestStrip(strip) => job::run_test_strip(strip),
    }
}
