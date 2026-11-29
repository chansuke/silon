use std::convert::Infallible;

use gpui::{App, ClipboardItem};
use inspector_core::http::Call;
use inspector_core::{Inspector, InspectorAction, InspectorEffect};
use silon_core::{BoxFuture, BoxStream, converse};
use silon_gpui::AppEffectRunner;
use smol::net::TcpStream;
use smol::stream::{self, StreamExt};

/// Connects the inspector to the app it inspects. What it says and makes of
/// the answers lives in `inspector_core`.
pub struct InspectorRunner;

impl AppEffectRunner<Inspector> for InspectorRunner {
    fn run(
        &self,
        effect: InspectorEffect,
        cx: &mut App,
    ) -> BoxFuture<'static, Option<InspectorAction>> {
        match effect {
            InspectorEffect::Call { id, addr, request } => {
                let call = Call::new(id, addr.clone(), request);
                let connect = async move { TcpStream::connect(addr).await };
                let mut answer = converse(call, connect, stream::pending());
                Box::pin(async move { answer.next().await })
            }
            InspectorEffect::Wait { id, delay } => Box::pin(async move {
                smol::Timer::after(delay).await;
                Some(InspectorAction::Elapsed { id })
            }),
            InspectorEffect::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                Box::pin(async { None })
            }
        }
    }

    fn subscribe(&self, subscription: Infallible) -> BoxStream<'static, InspectorAction> {
        match subscription {}
    }
}
