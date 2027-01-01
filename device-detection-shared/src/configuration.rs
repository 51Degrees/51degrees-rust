/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2027 51 Degrees Mobile Experts Limited, Davidson House,
 * Forbury Square, Reading, Berkshire, United Kingdom RG1 3EU.
 *
 * This Original Work is licensed under the European Union Public Licence
 * (EUPL) v.1.2 and is subject to its terms as set out below.
 *
 * If a copy of the EUPL was not distributed with this file, You can obtain
 * one at https://opensource.org/licenses/EUPL-1.2.
 *
 * The 'Compatible Licences' set out in the Appendix to the EUPL (as may be
 * amended by the European Commission) shall be deemed incompatible for
 * the purposes of the Work and the provisions of the compatibility
 * clause in Article 5 of the EUPL shall not apply.
 *
 * If using the Work as, or as part of, a network application, by
 * including the attribution notice(s) required under Article 5 of the EUPL
 * in the end user terms of the application under an appropriate heading,
 * such notice(s) shall fulfill the requirements of that article.
 * ********************************************************************* */

//! The high entropy decoder element made from a pipeline configuration, so a
//! configuration file can name it. See
//! [`fiftyone_pipeline_core::configuration`].
//!
//! [`add_builders`] adds `UachJsConversionElementBuilder`, which has no
//! settings and makes the deprecated [`UachJsConversionElement`]. No engine
//! reads the element's data.

use std::sync::Arc;

use fiftyone_pipeline_core::configuration::{BuildContext, BuilderDefinition, BuilderRegistry};
use fiftyone_pipeline_core::FlowElement;

#[allow(deprecated)]
use crate::UachJsConversionElement;

/// Add the high entropy decoder's builder to `registry`, as
/// `UachJsConversionElementBuilder`. A builder of your own with that name is
/// used in its place. Returns `registry` for chaining.
pub fn add_builders(registry: &mut BuilderRegistry) -> &mut BuilderRegistry {
    registry.add(uach_js_conversion_element_builder())
}

/// Makes the [`UachJsConversionElement`]. It has no settings.
struct UachJsConversionElementBuilder;

#[allow(deprecated)]
fn uach_js_conversion_element_builder() -> BuilderDefinition<UachJsConversionElementBuilder> {
    BuilderDefinition::new(
        "UachJsConversionElementBuilder",
        |_: UachJsConversionElementBuilder, _: &mut BuildContext| {
            Ok(Arc::new(UachJsConversionElement::new()) as Arc<dyn FlowElement>)
        },
    )
    .build_method(Vec::new(), |_, _| Ok(UachJsConversionElementBuilder))
    .gives_way()
}
