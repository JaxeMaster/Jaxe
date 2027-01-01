//! Both replacements of the title's material mask pass decode the stored
//! specular colour as the title does: x² · (2 − x²). With (2 − x) a smooth
//! surface can fall just below the limit of a lighting flag.
use std::path::Path;

#[test]
fn material_masks_square_the_specular_before_the_decode() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    for pack in ["fast-cs", "lighting-history"] {
        let path = dir.join(pack).join("f0c91b4d2578f5bf.compute.hlsl");
        let text = std::fs::read_to_string(path).unwrap();
        assert!(
            text.contains("specSq  = gbSpec.xyz * gbSpec.xyz;")
                && text.contains("baseAlb = specSq * (2.0f - specSq);"),
            "{pack}"
        );
    }
}
