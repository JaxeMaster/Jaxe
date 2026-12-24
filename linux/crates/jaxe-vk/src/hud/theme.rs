//! The HUD's colours, taken from the launcher's own palette (`launcher/ui/kit.slint`, its original
//! theme) so the game's overlays and the launcher read as one product: near-black surfaces, grey
//! ink and dividers, and the launcher red as the only accent. Green and amber appear only where
//! they carry meaning, never as a second accent.

use super::paint::Colour;

/// The launcher's page: the surface an overlay floats on.
pub(crate) const PAGE: Colour = Colour(0x0d, 0x0c, 0x0e, 255);
/// Figures, values and headings.
pub(crate) const TEXT: Colour = Colour(0xf5, 0xf2, 0xf2, 255);
/// Names, units and the quieter half of a line.
pub(crate) const MUTED: Colour = Colour(0xb4, 0xab, 0xae, 255);
/// Dividers, panel borders and empty tracks.
pub(crate) const LINE: Colour = Colour(0x32, 0x2b, 0x2e, 255);
