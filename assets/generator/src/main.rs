//! Renders `icon.svg` and `icon-paused.svg` into multi-size .ico files.
//!
//! Sizes with their own drawing in `small` use it: there the frame and the falling grain are
//! heavier and sit on whole pixels, because the plain drawing turns to mush when scaled down.
//! Every other size is rendered from the 256-pixel drawing.
//!
//! ```powershell
//! cargo run --release --manifest-path assets/generator/Cargo.toml
//! ```

use std::{fs, path::Path};

use anyhow::{Context, Result};
use ico::{IconDir, IconDirEntry, IconImage, ResourceType};
use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg::{Options, Resolvers, Tree},
};

/// Windows asks for 20, 24, 32 and 40 in the tray at 125%, 150%, 200% and 250% display scaling.
const SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];

fn render(svg: &Path, size: u32) -> Result<IconImage> {
    let text = fs::read(svg).with_context(|| format!("could not read {}", svg.display()))?;
    let tree = Tree::from_data(&text, &Options::default(), &Resolvers::default())?;
    let mut pixmap = Pixmap::new(size, size).context("invalid size")?;
    let scale = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    Ok(IconImage::from_rgba_data(size, size, rgba))
}

fn main() -> Result<()> {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("no assets folder")?;
    for (suffix, output) in [("", "chronolog.ico"), ("-paused", "chronolog-paused.ico")] {
        let mut icon = IconDir::new(ResourceType::Icon);
        for size in SIZES {
            let fitted = assets.join(format!("small/{size}{suffix}.svg"));
            let svg = if fitted.exists() {
                fitted
            } else {
                assets.join(format!("icon{suffix}.svg"))
            };
            icon.add_entry(IconDirEntry::encode(&render(&svg, size)?)?);
        }
        let path = assets.join(output);
        icon.write(fs::File::create(&path)?)?;
        println!("{}", path.display());
    }
    Ok(())
}
