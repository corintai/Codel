#[path = "../codel-sdk-rust/bundle.rs"]
mod bundle;

fn main() {
    bundle::embed("../../skills/codel-toolkit");
}
