//! One file may drive both a color node and a data node. Keep the original
//! samples separate from the display-independent color view.
use super::{Arc, ColorSpace, DynamicImage, Encoding};
use pentimento_color::{ProfiledImage, profiled_acescg};

/// An explicitly supplied image. Unlabeled MaterialX color nodes honor its
/// embedded profile. Data and explicit colorspace labels use the source pixels.
#[derive(Clone)]
pub struct MaterialImage {
    source: Arc<DynamicImage>,
    associated: bool,
    color: Result<(Arc<DynamicImage>, Encoding), String>,
}

impl MaterialImage {
    /// The caller supplies the corresponding decoded samples and encoded file.
    /// An unsupported profile is reported only when a node requests its colors.
    pub fn from_file(source: Arc<DynamicImage>, bytes: &[u8]) -> Self {
        let associated = bytes.starts_with(b"\x76\x2f\x31\x01");
        let color = profiled_acescg(bytes, &source).map(|image| match image {
            ProfiledImage::Untagged => {
                let linear = Encoding::Linear(ColorSpace::Rec709);
                (
                    source.clone(),
                    if associated {
                        linear.associated()
                    } else {
                        linear
                    },
                )
            }
            ProfiledImage::Srgb8 => (source.clone(), Encoding::Srgb),
            ProfiledImage::AcesCg(mut pixels) => {
                if associated {
                    pentimento_color::unassociate(&mut pixels);
                }
                (
                    Arc::new(DynamicImage::ImageRgba32F(pixels)),
                    Encoding::Linear(ColorSpace::AcesCg),
                )
            }
        });
        Self {
            source,
            color,
            associated,
        }
    }

    pub(crate) fn inline(source: Arc<DynamicImage>, srgb: bool, ap1: bool) -> Self {
        let encoding = if ap1 {
            Encoding::Linear(ColorSpace::AcesCg)
        } else if srgb {
            Encoding::Srgb
        } else {
            Encoding::Linear(ColorSpace::Rec709)
        };
        Self {
            source: source.clone(),
            associated: false,
            color: Ok((source, encoding)),
        }
    }

    pub(super) fn bind(
        &self,
        explicit: Option<Encoding>,
    ) -> Result<(Arc<DynamicImage>, Encoding), String> {
        if self.source.width() == 0 || self.source.height() == 0 {
            return Err("empty image".into());
        }
        match explicit {
            Some(encoding) => Ok((
                self.source.clone(),
                if self.associated {
                    encoding.associated()
                } else {
                    encoding
                },
            )),
            None => self.color.clone(),
        }
    }
}
