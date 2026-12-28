/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2026 51 Degrees Mobile Experts Limited, Davidson House,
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

//! An implementation of [`DeviceData`] written outside these crates.
//! Every accessor has a default body, so such an implementation compiles
//! without writing any accessor, and keeps compiling when a property is added.

use std::any::Any;

use fiftyone_device_detection_shared::{DeviceData, DeviceDataBase, GENERATED_PROPERTY_TYPES};
use fiftyone_pipeline_core::{ElementData, NoValueError, PropertyValue, PropertyValueType};
use fiftyone_pipeline_engines::{AspectData, AspectDataBase, AspectPropertyValue};

/// Implements the supertraits for a struct holding an [`AspectDataBase`] in
/// `base`, as code outside these crates usually does.
macro_rules! aspect_data {
    ($name:ident) => {
        impl ElementData for $name {
            fn get(&self, name: &str) -> Result<PropertyValue, NoValueError> {
                self.base.get(name)
            }

            fn keys(&self) -> Vec<String> {
                self.base.keys()
            }

            fn as_any(&self) -> &dyn Any {
                self
            }

            fn as_any_mut(&mut self) -> &mut dyn Any {
                self
            }
        }

        impl AspectData for $name {
            fn engine_keys(&self) -> &[String] {
                self.base.engine_keys()
            }

            fn cache_hit(&self) -> bool {
                self.base.cache_hit()
            }
        }
    };
}

/// Writes no accessor.
struct NoAccessors {
    base: AspectDataBase,
}

aspect_data!(NoAccessors);

impl DeviceData for NoAccessors {}

/// Writes `browser_name` only.
struct BrowserNameOnly {
    base: AspectDataBase,
}

aspect_data!(BrowserNameOnly);

impl DeviceData for BrowserNameOnly {
    fn browser_name(&self) -> AspectPropertyValue<String> {
        AspectPropertyValue::new("Chrome".to_owned())
    }
}

/// The reason a default accessor gives.
fn not_provided(name: &str) -> String {
    format!("Property '{name}' is not provided by this implementation of DeviceData.")
}

/// The no-value reason of every accessor, or `None` where the accessor has a
/// value, in the order of [`GENERATED_PROPERTY_TYPES`].
fn reasons(data: &dyn DeviceData) -> Vec<Option<String>> {
    macro_rules! reasons {
        ($data:expr, $($accessor:ident),* $(,)?) => {
            vec![$($data.$accessor().no_value_message().map(str::to_owned)),*]
        };
    }
    reasons!(
        data,
        ajax_request_type,
        animation_timing,
        back_camera_mega_pixels,
        battery_capacity,
        bits_per_pixel,
        blob_builder,
        browser_audio_codecs_decode,
        browser_audio_codecs_encode,
        browser_discontinued_age,
        browser_discontinued_month,
        browser_discontinued_year,
        browser_family,
        browser_logos,
        browser_name,
        browser_preview_age,
        browser_preview_month,
        browser_preview_year,
        browser_property_source,
        browser_rank,
        browser_release_age,
        browser_release_month,
        browser_release_year,
        browser_source_project,
        browser_source_project_version,
        browser_vendor,
        browser_version,
        browser_video_codecs_decode,
        browser_video_codecs_encode,
        camera_types,
        canvas,
        ccpp_accept,
        cldc,
        contrast_ratio,
        cookies_capable,
        cpu,
        cpu_cores,
        cpu_designer,
        cpu_maximum_frequency,
        crawler_logos,
        crawler_name,
        crawler_product_tokens,
        crawler_url,
        crawler_usage,
        css_background,
        css_border_image,
        css_canvas,
        css_color,
        css_column,
        css_flexbox,
        css_font,
        css_grid,
        css_images,
        css_media_queries,
        css_min_max,
        css_overflow,
        css_position,
        css_text,
        css_transforms,
        css_transitions,
        css_ui,
        data_set,
        data_url,
        default_app_stores,
        device_certifications,
        device_id,
        device_orientation,
        device_ram,
        device_ram_variants,
        device_type,
        difference,
        drift,
        durability,
        dynamic_contrast_ratio,
        energy_consumption_per_year,
        expansion_slot_max_size,
        expansion_slot_type,
        fetch,
        file_reader,
        file_saver,
        file_writer,
        form_data,
        frequency_bands,
        front_camera_mega_pixels,
        fullscreen,
        geo_location,
        gpu,
        gpu_designer,
        hardware_audio_codecs_decode,
        hardware_audio_codecs_encode,
        hardware_carrier,
        hardware_family,
        hardware_images,
        hardware_model,
        hardware_model_variants,
        hardware_name,
        hardware_name_prefix,
        hardware_name_version,
        hardware_profile_source,
        hardware_rank,
        hardware_vendor,
        hardware_video_codecs_decode,
        hardware_video_codecs_encode,
        has3_d_camera,
        has3_d_screen,
        has_camera,
        has_click_wheel,
        has_keypad,
        has_nfc,
        has_qwerty_pad,
        has_removable_battery,
        has_touch_screen,
        has_track_pad,
        has_virtual_qwerty,
        has_web_driver,
        has_web_driver_java_script,
        history,
        html_media_capture,
        html5,
        html5_audio,
        html5_video,
        html_version,
        http2,
        http_live_streaming,
        iframe,
        indexed_db,
        internal_storage_variants,
        in_vr_mode,
        is_artificial_intelligence,
        is_console,
        is_crawler,
        is_data_minimising,
        is_email_browser,
        is_emulating_desktop,
        is_emulating_device,
        is_e_reader,
        is_hardware_group,
        is_headless,
        is_media_hub,
        is_mobile,
        is_platform_version_frozen,
        is_screen_foldable,
        is_small_screen,
        is_smart_phone,
        is_smart_watch,
        is_tablet,
        is_tv,
        is_verifiedi_phone,
        is_verifiedi_phone_java_script,
        is_visible,
        is_visible_java_script,
        is_web_app,
        iterations,
        javascript,
        java_script_browser_override,
        javascript_can_manipulate_css,
        javascript_can_manipulate_dom,
        javascript_get_element_by_id,
        javascript_get_high_entropy_values,
        javascript_hardware_profile,
        javascript_image_optimiser,
        javascript_preferred_geo_loc_api,
        javascript_supports_event_listener,
        javascript_supports_events,
        javascript_supports_inner_html,
        javascript_version,
        jpeg2000,
        j_query_mobile_support,
        json,
        layout_engine,
        masking,
        matched_nodes,
        max_internal_storage,
        max_number_of_sim_cards,
        max_standby_time,
        max_talk_time,
        max_usage_time,
        meter,
        method,
        midp,
        native_brand,
        native_device,
        native_model,
        native_name,
        native_platform,
        number_of_screens,
        oem,
        on_power_consumption,
        pixel_ratio,
        pixel_ratio_javascript,
        platform_discontinued_age,
        platform_discontinued_month,
        platform_discontinued_year,
        platform_logos,
        platform_name,
        platform_preview_age,
        platform_preview_month,
        platform_preview_year,
        platform_rank,
        platform_release_age,
        platform_release_month,
        platform_release_year,
        platform_vendor,
        platform_version,
        popularity,
        post_message,
        preload,
        price_band,
        profiles,
        progress,
        promise,
        prompts,
        refresh_rate,
        release_age,
        release_month,
        release_year,
        satellite_navigation_types,
        screen_inches_diagonal,
        screen_inches_diagonal_rounded,
        screen_inches_height,
        screen_inches_square,
        screen_inches_width,
        screen_mm_diagonal,
        screen_mm_diagonal_rounded,
        screen_mm_height,
        screen_mm_square,
        screen_mm_width,
        screen_pixels_height,
        screen_pixels_height_java_script,
        screen_pixels_physical_height,
        screen_pixels_physical_width,
        screen_pixels_width,
        screen_pixels_width_java_script,
        screen_type,
        second_back_camera_mega_pixels,
        second_front_camera_mega_pixels,
        second_screen_inches_diagonal,
        second_screen_inches_diagonal_rounded,
        second_screen_inches_height,
        second_screen_inches_square,
        second_screen_inches_width,
        second_screen_mm_diagonal,
        second_screen_mm_diagonal_rounded,
        second_screen_mm_height,
        second_screen_mm_square,
        second_screen_mm_width,
        second_screen_pixels_height,
        second_screen_pixels_width,
        selector,
        service_workers,
        set_header_browser_accept_ch,
        set_header_hardware_accept_ch,
        set_header_platform_accept_ch,
        so_c,
        so_c_designer,
        so_c_model,
        software_audio_codecs_decode,
        software_audio_codecs_encode,
        software_video_codecs_decode,
        software_video_codecs_encode,
        specific_absorbtion_rate_eu,
        specific_absorbtion_rate_us,
        streaming_accept,
        suggested_image_button_height_mms,
        suggested_image_button_height_pixels,
        suggested_link_size_pixels,
        suggested_link_size_points,
        supported_bearers,
        supported_bluetooth,
        supported_bluetooth_profiles,
        supported_bluetooth_version,
        supported_camera_features,
        supported_charger_types,
        supported_io,
        supported_sensor_types,
        supported_sim_card_types,
        supports24p,
        supports_phone_calls,
        supports_tls_ssl,
        supports_web_gl,
        supports_wi_di,
        svg,
        tac,
        third_party_cookies_enabled,
        third_party_cookies_enabled_java_script,
        touch_events,
        track,
        user_agents,
        video,
        viewport,
        web_p,
        web_workers,
        weight_with_battery,
        weight_without_battery,
        xhr2,
    )
}

#[test]
fn an_implementation_writing_no_accessor_gives_a_reason_for_each() {
    let data = NoAccessors {
        base: AspectDataBase::new("device"),
    };
    let reasons = reasons(&data);
    assert_eq!(reasons.len(), GENERATED_PROPERTY_TYPES.len());
    for (reason, (name, _)) in reasons.iter().zip(GENERATED_PROPERTY_TYPES) {
        assert_eq!(reason.as_deref(), Some(not_provided(name).as_str()));
    }
}

#[test]
fn an_accessor_the_implementation_writes_is_the_one_used() {
    let data = BrowserNameOnly {
        base: AspectDataBase::new("device"),
    };
    assert_eq!(
        data.browser_name().value().map(String::as_str),
        Ok("Chrome")
    );
    assert_eq!(
        data.is_mobile().no_value_message(),
        Some(not_provided("IsMobile").as_str())
    );
}

/// The data base reads every accessor from its stores, so none falls back to
/// the default body.
#[test]
fn the_data_base_reads_every_accessor_from_its_stores() {
    let mut data = DeviceDataBase::new();
    for (name, value_type) in GENERATED_PROPERTY_TYPES {
        let value = match value_type {
            PropertyValueType::Bool => PropertyValue::Bool(true),
            PropertyValueType::Integer => PropertyValue::Integer(1),
            PropertyValueType::Double => PropertyValue::Double(1.0),
            PropertyValueType::String => PropertyValue::String("text".into()),
            PropertyValueType::JavaScript => PropertyValue::JavaScript("text".into()),
            PropertyValueType::StringList => PropertyValue::StringList(vec!["text".into()]),
            other => panic!("{name} has the type {other:?}, which this test does not set"),
        };
        data.insert(name, value);
    }
    let reasons = reasons(&data);
    assert_eq!(reasons.len(), GENERATED_PROPERTY_TYPES.len());
    for (reason, (name, _)) in reasons.iter().zip(GENERATED_PROPERTY_TYPES) {
        assert!(reason.is_none(), "{name} gave {reason:?}");
    }
}
