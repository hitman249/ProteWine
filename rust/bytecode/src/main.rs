//! Build-time: dist/ui.js → QuickJS bytecode.
//! Рантайм исполняет байткод через `Module::load`, без парсинга исходника.

use std::fs;

use anyhow::Context as _;
use rquickjs::{Context, Module, Runtime, WriteOptions, WriteOptionsEndianness};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let source_path = args.next().context("usage: bytecode <ui.js> <ui.qjs>")?;
    let output_path = args.next().context("usage: bytecode <ui.js> <ui.qjs>")?;
    let source = fs::read_to_string(&source_path).with_context(|| format!("read {source_path}"))?;

    let runtime = Runtime::new().context("QuickJS runtime")?;
    let context = Context::full(&runtime).context("QuickJS context")?;
    let bytes = context.with(|ctx| -> anyhow::Result<Vec<u8>> {
        let module = Module::declare(ctx.clone(), "protewine", source).context("declare module")?;
        module
            .write(WriteOptions {
                endianness: WriteOptionsEndianness::Native,
                allow_shared_array_buffer: false,
                object_reference: false,
                strip_source: true,
                strip_debug: true,
            })
            .context("write bytecode")
    })?;

    fs::write(&output_path, &bytes).with_context(|| format!("write {output_path}"))?;
    println!("[bytecode] {output_path}: {} KiB", bytes.len() / 1024);
    Ok(())
}
