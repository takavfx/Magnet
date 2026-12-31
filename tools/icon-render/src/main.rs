use std::{error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for name in ["app-icon", "app-icon-scanning"] {
        render_icon(&root, name)?;
    }
    Ok(())
}

fn render_icon(root: &std::path::Path, name: &str) -> Result<(), Box<dyn Error>> {
    let svg = fs::read(root.join(format!("assets/{name}.svg")))?;
    let tree = resvg::usvg::Tree::from_data(&svg, &resvg::usvg::Options::default())?;
    let size = tree.size().to_int_size();
    let mut image = resvg::tiny_skia::Pixmap::new(size.width(), size.height())
        .ok_or("invalid icon dimensions")?;
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut image.as_mut());
    image.save_png(root.join(format!("assets/{name}.png")))?;
    Ok(())
}
