//! Prints what this desktop publishes about its look:
//!
//!     cargo run -p wds-desktop --example detect

fn main() {
    let style = wds_desktop::detect();
    println!("font:      {:?}", style.font);
    println!("mono font: {:?}", style.mono_font);
    println!("accent:    {:?}", style.accent);
    println!("px/pt:     {}", style.pixels_per_point);
    println!("light:     {:?}", style.palette(false));
    println!("dark:      {:?}", style.palette(true));
}
