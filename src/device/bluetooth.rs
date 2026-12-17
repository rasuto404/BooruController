use buttplug_core::message::serializer::{ButtplugMessageSerializer, ButtplugSerializedMessage};
use buttplug_server::{
    ButtplugServer, ButtplugServerBuilder,
    device::{
        ServerDeviceManagerBuilder, hardware::communication::HardwareCommunicationManagerBuilder,
    },
    message::{ButtplugServerMessageVariant, serializer::ButtplugServerJSONSerializer},
};
use buttplug_server_device_config::load_protocol_configs;
use buttplug_server_hwmgr_btleplug::BtlePlugCommunicationManagerBuilder;
use futures_util::{StreamExt, stream::BoxStream};
use std::{collections::VecDeque, time::Duration};
use tokio::{runtime::Runtime, time::timeout};

pub(super) struct Bluetooth {
    runtime: Runtime,
    server: ButtplugServer,
    events: BoxStream<'static, ButtplugServerMessageVariant>,
    serializer: ButtplugServerJSONSerializer,
    replies: VecDeque<ButtplugServerMessageVariant>,
}

impl Bluetooth {
    pub(super) fn connect() -> Result<Self, String> {
        Self::start(BtlePlugCommunicationManagerBuilder::default())
            .map_err(|e| format!("Could not start Bluetooth: {e}"))
    }

    fn start(manager: impl HardwareCommunicationManagerBuilder + 'static) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let config = load_protocol_configs(&None, &None, false)
            .and_then(|mut config| config.finish())
            .map_err(|e| e.to_string())?;
        let server = {
            let _runtime = runtime.enter();
            let devices = ServerDeviceManagerBuilder::new(config)
                .comm_manager(manager)
                .finish()
                .map_err(|e| e.to_string())?;
            ButtplugServerBuilder::new(devices)
                .name("BooruController Bluetooth")
                .max_ping_time(10_000)
                .finish()
                .map_err(|e| e.to_string())?
        };
        let events = server.event_stream().boxed();
        Ok(Self {
            runtime,
            server,
            events,
            serializer: ButtplugServerJSONSerializer::default(),
            replies: VecDeque::new(),
        })
    }

    pub(super) fn send(&mut self, batch: String) -> Result<(), String> {
        let requests = self
            .serializer
            .deserialize(&batch.into())
            .map_err(|e| e.to_string())?;
        for request in requests {
            let reply = self
                .runtime
                .block_on(async {
                    timeout(Duration::from_secs(2), self.server.parse_message(request)).await
                })
                .map_err(|_| "The Bluetooth device server stopped responding.")?;
            self.replies.push_back(reply.unwrap_or_else(|error| error));
        }
        Ok(())
    }

    pub(super) fn read(&mut self) -> Result<Option<String>, String> {
        let reply = match self.replies.pop_front() {
            Some(reply) => reply,
            None => match self
                .runtime
                .block_on(async { timeout(Duration::from_millis(18), self.events.next()).await })
            {
                Ok(Some(event)) => event,
                Ok(None) => return Err("The Bluetooth device server closed.".into()),
                Err(_) => return Ok(None),
            },
        };
        match self.serializer.serialize(&[reply]) {
            ButtplugSerializedMessage::Text(text) => Ok(Some(text)),
            _ => Err("Unexpected Bluetooth device server response.".into()),
        }
    }

    pub(super) fn close(&self) {
        self.runtime.block_on(async {
            let _ = self.server.shutdown().await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{Device, Kind, Transport, Wire};
    use buttplug_server::device::hardware::simulated::{
        SimulatedDeviceEntry, SimulatedHardwareCommunicationManagerBuilder,
    };
    use serde_json::{Value, json};
    use std::time::Instant;

    #[test]
    fn embedded_server_scans_and_accepts_v3_output_and_stop() {
        let manager =
            SimulatedHardwareCommunicationManagerBuilder::new(vec![SimulatedDeviceEntry {
                identifier: "simulated-1vibe".into(),
                display_name: None,
                address: "test-device".into(),
            }]);
        let mut wire = Wire {
            transport: Transport::Bluetooth(Box::new(Bluetooth::start(manager).unwrap())),
            id: 0,
        };
        fn receive(wire: &mut Wire, matches: impl Fn(&Value) -> bool) -> Value {
            let deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < deadline {
                if let Some(text) = wire.read().unwrap() {
                    for message in serde_json::from_str::<Vec<Value>>(&text).unwrap() {
                        assert!(message.get("Error").is_none(), "{message}");
                        if matches(&message) {
                            return message;
                        }
                    }
                }
            }
            panic!("Expected an embedded Buttplug message");
        }
        wire.send(json!({"RequestServerInfo":{"ClientName":"Test","MessageVersion":3}}))
            .unwrap();
        receive(&mut wire, |msg| msg.get("ServerInfo").is_some());
        wire.send(json!({"StartScanning":{}})).unwrap();
        receive(&mut wire, |msg| msg.get("DeviceAdded").is_some());
        wire.send(json!({"RequestDeviceList":{}})).unwrap();
        let list = receive(&mut wire, |msg| msg.get("DeviceList").is_some());
        let device = Device::parse(&list["DeviceList"]["Devices"][0]).unwrap();
        assert!(device.kinds().any(|kind| kind == Kind::Vibrate));
        for cmd in device.outputs(crate::device::Limits::default(), 0.2, 0.2) {
            wire.send(cmd).unwrap();
            receive(&mut wire, |msg| msg.get("Ok").is_some());
        }
        wire.stop(device.index).unwrap();
        receive(&mut wire, |msg| msg.get("Ok").is_some());
        if let Transport::Bluetooth(bluetooth) = &wire.transport {
            bluetooth.close();
        }
    }
}
