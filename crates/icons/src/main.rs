//! `cargo run -p para-send-icons` draws every icon file again. The Mac's `.icns` isn't here: `cargo parallax` makes it
//! from `icon.svg`.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg::{self, Options, Resolvers, Tree},
};

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error("{0}: {1}")]
    File(PathBuf, io::Error),
    #[error("{0} is not a drawing: {1}")]
    Drawing(&'static str, usvg::Error),
    #[error("cannot write a picture: {0}")]
    Picture(String),
}

enum Format {
    Png,
    /// Bare RGBA, for the tray.
    Rgba,
    /// Windows' format: a picture for each size.
    Ico,
}

const APP: &str = "icon.svg";
const MARK: &str = "mark.svg";
/// Under this many pixels the app icon is drawn from its simpler form.
const SMALL: (u32, &str) = (32, "icon-small.svg");

/// Every file there is: where, from what, at which sizes. A size goes where the path says `{}`.
const FILES: [(&str, &str, Format, &[u32]); 5] = [
    // The menu bar takes 22 points at 2x.
    ("tray-mac.rgba", MARK, Format::Rgba, &[44]),
    // Panels and taskbars are light or dark and don't say which, so there it is the tile, readable on both.
    ("tray.rgba", APP, Format::Rgba, &[64]),
    ("windows/icon.ico", APP, Format::Ico, &[16, 20, 24, 32, 40, 48, 64, 96, 128, 256]),
    (
        "linux/hicolor/{}x{}/apps/io.github.xuckless.parasend.png",
        APP,
        Format::Png,
        &[16, 22, 24, 32, 48, 64, 128, 256, 512],
    ),
    ("icon.png", APP, Format::Png, &[256]),
];
/// Kept as drawings: Linux scales these itself.
const COPIES: [(&str, &str); 2] = [
    (APP, "linux/hicolor/scalable/apps/io.github.xuckless.parasend.svg"),
    (MARK, "linux/hicolor/symbolic/apps/io.github.xuckless.parasend-symbolic.svg"),
];

fn main() -> Result<(), Error> {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/assets");
    for (path, source, format, sizes) in FILES {
        let pictures = sizes.iter().map(|size| draw(&assets, source, *size)).collect::<Result<Vec<_>, _>>()?;
        match format {
            Format::Ico => write(&assets.join(path), &ico(&pictures)?)?,
            Format::Rgba | Format::Png => {
                for picture in &pictures {
                    let bytes = if matches!(format, Format::Png) { png(picture)? } else { rgba(picture) };
                    write(&assets.join(path.replace("{}", &picture.width().to_string())), &bytes)?;
                }
            }
        }
    }
    for (from, to) in COPIES {
        write(&assets.join(to), &read(&assets.join(from))?)?;
    }
    Ok(())
}

fn draw(assets: &Path, source: &'static str, size: u32) -> Result<Pixmap, Error> {
    let source = if source == APP && size < SMALL.0 { SMALL.1 } else { source };
    let tree = Tree::from_data(&read(&assets.join(source))?, &Options::default(), &Resolvers::default())
        .map_err(|error| Error::Drawing(source, error))?;
    let mut picture = Pixmap::new(size, size).ok_or_else(|| Error::Picture(format!("{size} px")))?;
    let scale = size as f32 / tree.size().width();
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut picture.as_mut());
    Ok(picture)
}

fn rgba(picture: &Pixmap) -> Vec<u8> {
    let colours = picture.pixels().iter().map(|pixel| pixel.demultiply());
    colours.flat_map(|colour| [colour.red(), colour.green(), colour.blue(), colour.alpha()]).collect()
}

fn png(picture: &Pixmap) -> Result<Vec<u8>, Error> {
    picture.encode_png().map_err(|error| Error::Picture(error.to_string()))
}

fn ico(pictures: &[Pixmap]) -> Result<Vec<u8>, Error> {
    let wrong = |error: io::Error| Error::Picture(error.to_string());
    let mut all = ico::IconDir::new(ico::ResourceType::Icon);
    for picture in pictures {
        let image = ico::IconImage::from_rgba_data(picture.width(), picture.height(), rgba(picture));
        all.add_entry(ico::IconDirEntry::encode(&image).map_err(wrong)?);
    }
    let mut bytes = Vec::new();
    all.write(io::Cursor::new(&mut bytes)).map_err(wrong)?;
    Ok(bytes)
}

fn read(path: &Path) -> Result<Vec<u8>, Error> {
    fs::read(path).map_err(|error| Error::File(path.to_owned(), error))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let folder = path.parent().unwrap_or(path);
    fs::create_dir_all(folder)
        .and_then(|()| fs::write(path, bytes))
        .map_err(|error| Error::File(path.to_owned(), error))
}
