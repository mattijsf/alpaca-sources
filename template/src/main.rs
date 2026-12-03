// SPDX-License-Identifier: GPL-3.0-or-later

//! Plugin binary entry point for [`alpaca_source_template::TemplateSource`].

#![forbid(unsafe_code)]

use std::sync::Arc;

use alpaca_source_template::TemplateSource;

fn main() -> std::io::Result<()> {
    alpaca_sources::plugin::serve(Arc::new(TemplateSource::new()))
}
