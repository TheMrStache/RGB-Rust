use super::HidTransport;
use super::apiv0_acpi::AcpiLightingTransport;
use std::collections::VecDeque;
use std::sync::Mutex;

/// Virtual HID transport simulator for zero-hardware protocol & fault-injection tests.
pub struct MockHidTransport {
    pub output_writes: Mutex<Vec<Vec<u8>>>,
    pub feature_writes: Mutex<Vec<Vec<u8>>>,
    pub input_reads: Mutex<usize>,
    pub input_replies: Mutex<VecDeque<Vec<u8>>>,
    pub fail_output_with: Mutex<Option<String>>,
    pub fail_feature_with: Mutex<Option<String>>,
}

impl MockHidTransport {
    pub fn with_replies(replies: Vec<Vec<u8>>) -> Self {
        Self {
            output_writes: Mutex::new(Vec::new()),
            feature_writes: Mutex::new(Vec::new()),
            input_reads: Mutex::new(0),
            input_replies: Mutex::new(VecDeque::from(replies)),
            fail_output_with: Mutex::new(None),
            fail_feature_with: Mutex::new(None),
        }
    }

    pub fn inject_output_failure(&self, err: impl Into<String>) {
        *self.fail_output_with.lock().unwrap() = Some(err.into());
    }
}

impl HidTransport for MockHidTransport {
    fn write_output_report(&self, data: &[u8]) -> Result<(), String> {
        if let Some(err) = self.fail_output_with.lock().unwrap().as_ref() {
            return Err(err.clone());
        }
        self.output_writes.lock().unwrap().push(data.to_vec());
        Ok(())
    }

    fn get_input_report(&self, buf: &mut [u8]) -> Result<usize, String> {
        *self.input_reads.lock().unwrap() += 1;
        let mut q = self.input_replies.lock().unwrap();
        let Some(next) = q.pop_front() else {
            return Err("No scripted input report".to_string());
        };
        let n = next.len().min(buf.len());
        buf[..n].copy_from_slice(&next[..n]);
        Ok(n)
    }

    fn write_feature_report(&self, data: &[u8]) -> Result<(), String> {
        if let Some(err) = self.fail_feature_with.lock().unwrap().as_ref() {
            return Err(err.clone());
        }
        self.feature_writes.lock().unwrap().push(data.to_vec());
        Ok(())
    }
}

/// Virtual ACPI/WMI 4-byte lighting transport simulator for Aurora R7 / APIv0 tests.
pub struct MockAcpiTransport {
    pub packets: Mutex<Vec<[u8; 4]>>,
}

impl MockAcpiTransport {
    pub fn new() -> Self {
        Self {
            packets: Mutex::new(Vec::new()),
        }
    }
}

impl Default for MockAcpiTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl AcpiLightingTransport for MockAcpiTransport {
    fn write_acpi_color_packet(&self, packet: [u8; 4]) -> Result<(), String> {
        self.packets.lock().unwrap().push(packet);
        Ok(())
    }
}
