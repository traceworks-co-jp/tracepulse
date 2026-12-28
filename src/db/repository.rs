use crate::db::models::{
    AlertAcknowledgementFilter, AlertEvent, AlertHistoryFilter, AlertHistoryItem, AlertHistoryPage,
    Device, DeviceMetrics, FlowApplicationShare, FlowEndpointShare, FlowRecord, FlowSummary,
    FlowTimeseries, InterfacePortDelta, InterfaceSample, InterfaceSpike, ProtocolShare,
    RecentAlert, TopTalker,
};
use crate::error::AppError;
use rusqlite::types::Value;
use rusqlite::{OptionalExtension, params, params_from_iter};
use std::collections::HashMap;

#[derive(Debug)]
pub struct Repository {
    pub(super) connection: rusqlite::Connection,
    key: crate::crypto::MasterKey,
}

#[derive(Debug, Default)]
pub struct DashboardDeviceData {
    pub sys_object_id: Option<String>,
    pub metrics: Option<DeviceMetrics>,
    pub interfaces: HashMap<i32, Vec<InterfaceSample>>,
    pub error_spike: bool,
    pub community_configured: bool,
    pub snmp_individual_configured: bool,
}

fn parse_tags(json: String) -> rusqlite::Result<Vec<String>> {
    serde_json::from_str(&json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(10, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn alert_filter_clause(filter: &AlertHistoryFilter, include_status: bool) -> (String, Vec<Value>) {
    let mut clauses = Vec::new();
    let mut values = Vec::new();
    if let Some(severity) = &filter.severity {
        clauses.push("a.severity = ?");
        values.push(Value::Text(severity.clone()));
    }
    if let Some(query) = filter.query.as_deref().filter(|query| !query.is_empty()) {
        clauses.push(
            "(instr(lower(coalesce(d.display_name, '')), lower(?)) > 0
              OR instr(lower(coalesce(d.name, '')), lower(?)) > 0
              OR instr(lower(coalesce(d.ip, '')), lower(?)) > 0
              OR instr(lower(a.alert_type), lower(?)) > 0
              OR instr(lower(a.details), lower(?)) > 0)",
        );
        values.extend((0..5).map(|_| Value::Text(query.to_string())));
    }
    if let Some(days) = filter.days {
        clauses.push("datetime(a.created_at) >= datetime('now', ?)");
        values.push(Value::Text(format!("-{days} days")));
    }
    if include_status {
        match filter.status {
            AlertAcknowledgementFilter::All => {}
            AlertAcknowledgementFilter::Unacknowledged => {
                clauses.push("a.acknowledged_at IS NULL");
            }
            AlertAcknowledgementFilter::Acknowledged => {
                clauses.push("a.acknowledged_at IS NOT NULL");
            }
        }
    }
    let where_clause = if clauses.is_empty() {
        "1 = 1".to_string()
    } else {
        clauses.join(" AND ")
    };
    (where_clause, values)
}

impl Repository {
    pub fn device_sys_object_id(&self, device_id: i64) -> Result<Option<String>, AppError> {
        Ok(self
            .connection
            .query_row(
                "SELECT sys_object_id FROM device_snmp_identity WHERE device_id = ?1",
                [device_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn database_path(&self) -> Option<&str> {
        self.connection
            .path()
            .filter(|path| !path.is_empty() && *path != ":memory:")
    }

    pub fn save_device_sys_object_id(&self, ip: &str, oid: &str) -> Result<(), AppError> {
        if !crate::snmp::template::is_valid_oid(oid) {
            return Err(AppError::Validation("invalid numeric sysObjectID".into()));
        }
        self.connection.execute(
            "INSERT INTO device_snmp_identity(device_id,sys_object_id)
             SELECT id,?2 FROM devices WHERE ip=?1
             ON CONFLICT(device_id) DO UPDATE SET sys_object_id=excluded.sys_object_id",
            params![ip, oid],
        )?;
        Ok(())
    }

    pub fn save_snmp_definitions(
        &self,
        request: crate::snmp::management::SaveDefinitions,
    ) -> Result<serde_json::Value, AppError> {
        let mut state = crate::snmp::management::runtime()
            .write()
            .map_err(|_| AppError::Validation("template state lock poisoned".into()))?;
        let next = state.save(&self.connection, request)?;
        *state = next;
        state.view()
    }

    pub fn new(mut connection: rusqlite::Connection) -> Result<Self, AppError> {
        let key = super::credentials::protect(&mut connection)?;
        let repository = Self { connection, key };
        let has_credentials: bool = repository.connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='device_snmp_credentials')", [], |row| row.get(0))?;
        if has_credentials {
            let mut statement = repository.connection.prepare(
                "SELECT ip FROM devices JOIN device_snmp_credentials ON devices.id=device_id",
            )?;
            let addresses = statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for ip in addresses {
                repository.device_snmp_credentials(&ip)?;
            }
        }
        Ok(repository)
    }

    pub fn register_device_with_credentials(
        &self,
        device: &crate::device::DeviceConfig,
        credentials: Option<crate::snmp::credentials::SnmpCredentials>,
    ) -> Result<i64, AppError> {
        let transaction = self.connection.unchecked_transaction()?;
        self.check_registration_capacity(&device.ip)?;
        let community = self.protect_community(&device.ip, &device.community)?;
        self.connection.execute(
            "INSERT INTO devices(name,ip,community,device_type,status,last_seen_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![device.name,device.ip,community,device.device_type,device.status,device.last_seen_at],
        )?;
        let id = self.connection.last_insert_rowid();
        if let Some(mut credentials) = credentials {
            credentials.normalize()?;
            let plaintext = zeroize::Zeroizing::new(
                serde_json::to_string(&credentials)
                    .map_err(|_| AppError::Validation("invalid SNMP credentials".into()))?,
            );
            let envelope = self.key.encrypt(
                plaintext.as_bytes(),
                format!("TracePulse/devices/{}/snmp", device.ip).as_bytes(),
            )?;
            self.connection.execute(
                "INSERT INTO device_snmp_credentials(device_id,envelope) VALUES(?1,?2)",
                params![id, envelope],
            )?;
        }
        transaction.commit()?;
        Ok(id)
    }

    pub fn save_device(&self, device: &Device) -> Result<i64, AppError> {
        let transaction = self.connection.unchecked_transaction()?;
        self.check_registration_capacity(&device.ip)?;
        let community = self.protect_community(&device.ip, &device.community)?;
        let id = self.connection.execute(
            "INSERT INTO devices (name, ip, community, device_type, status, last_seen_at, created_at, updated_at, display_name, tags)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP, ?7, ?8)
             ON CONFLICT(ip) DO UPDATE SET
                 name = excluded.name,
                 community = excluded.community,
                 device_type = excluded.device_type,
                 status = excluded.status,
                 last_seen_at = excluded.last_seen_at,
                 updated_at = CURRENT_TIMESTAMP",
            params![
                device.name,
                device.ip,
                community,
                device.device_type,
                device.status,
                device.last_seen_at,
                device.display_name,
                serde_json::to_string(&device.tags).map_err(|error| AppError::Database(error.to_string()))?,
            ],
        )?;

        transaction.commit()?;
        Ok(id as i64)
    }

    pub fn save_device_config(
        &self,
        device: &crate::device::types::DeviceConfig,
    ) -> Result<i64, AppError> {
        let transaction = self.connection.unchecked_transaction()?;
        self.check_registration_capacity(&device.ip)?;
        let community = self.protect_community(&device.ip, &device.community)?;
        let maybe_existing = self.find_device_by_ip(&device.ip)?;
        let id = match maybe_existing {
            Some(existing) => {
                self.connection.execute(
                    "UPDATE devices SET name = ?1, community = ?2, device_type = ?3, status = ?4, last_seen_at = ?5, updated_at = CURRENT_TIMESTAMP WHERE id = ?6",
                    params![device.name, community, device.device_type, device.status, device.last_seen_at, existing.id.unwrap_or(0)],
                )?;
                existing.id.unwrap_or(0)
            }
            None => {
                self.connection.execute(
                    "INSERT INTO devices (name, ip, community, device_type, status, last_seen_at, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
                    params![device.name, device.ip, community, device.device_type, device.status, device.last_seen_at],
                )?;
                self.connection.query_row(
                    "SELECT id FROM devices WHERE ip = ?1",
                    params![device.ip],
                    |row| row.get::<_, i64>(0),
                )?
            }
        };

        transaction.commit()?;
        Ok(id)
    }

    fn check_registration_capacity(&self, ip: &str) -> Result<(), AppError> {
        let (exists, count): (bool, i64) = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM devices WHERE ip=?1), COUNT(*) FROM devices",
            [ip],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if !exists && count >= crate::device::MAX_MONITORED_NODES as i64 {
            return Err(AppError::Validation(format!(
                "Device registration limit reached ({} nodes per instance)",
                crate::device::MAX_MONITORED_NODES
            )));
        }
        Ok(())
    }

    pub fn find_device_by_ip(&self, ip: &str) -> Result<Option<Device>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, name, ip, community, device_type, status, last_seen_at, created_at, updated_at, display_name, tags FROM devices WHERE ip = ?1",
        )?;

        match stmt.query_row(params![ip], |row| {
            Ok(Device {
                id: row.get(0)?,
                name: row.get(1)?,
                ip: row.get(2)?,
                community: self.read_community(row.get(3)?, ip)?,
                device_type: row.get(4)?,
                status: row.get(5)?,
                last_seen_at: row.get(6)?,
                created_at: row.get(7)?,
                updated_at: row.get(8)?,
                display_name: row.get(9)?,
                tags: parse_tags(row.get(10)?)?,
            })
        }) {
            Ok(device) => Ok(Some(device)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    pub fn update_device_status(&self, ip: &str, status: &str) -> Result<(), AppError> {
        self.connection.execute(
            "UPDATE devices SET status = ?1, last_seen_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP WHERE ip = ?2",
            params![status, ip],
        )?;

        Ok(())
    }

    pub fn record_poll_diagnostic(
        &self,
        device_id: i64,
        error: Option<crate::snmp::client::PollFailureKind>,
    ) -> Result<(), AppError> {
        self.connection.execute(
            "INSERT INTO device_poll_diagnostics(device_id, error_kind, polled_at)
             VALUES (?1, ?2, CURRENT_TIMESTAMP)
             ON CONFLICT(device_id) DO UPDATE SET error_kind=excluded.error_kind, polled_at=excluded.polled_at",
            params![device_id, error.map(|kind| kind.as_str())],
        )?;
        Ok(())
    }

    pub fn update_device_status_with_transition(
        &self,
        device: &crate::device::types::DeviceConfig,
        status: &str,
        polling_succeeded: bool,
    ) -> Result<Option<crate::alert::event::AlertEvent>, AppError> {
        self.update_device_status_with_recovery_setting(device, status, polling_succeeded, true)
    }

    pub fn update_device_status_with_recovery_setting(
        &self,
        device: &crate::device::types::DeviceConfig,
        status: &str,
        polling_succeeded: bool,
        send_resolved: bool,
    ) -> Result<Option<crate::alert::event::AlertEvent>, AppError> {
        let transaction = self.connection.unchecked_transaction()?;
        let previous = transaction
            .query_row(
                "SELECT id, status FROM devices WHERE ip = ?1",
                params![device.ip],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let Some((device_id, previous_status)) = previous else {
            transaction.commit()?;
            return Ok(None);
        };

        transaction.execute(
            "UPDATE devices
             SET status = ?1,
                 last_seen_at = CASE WHEN ?2 THEN CURRENT_TIMESTAMP ELSE last_seen_at END,
                 updated_at = CURRENT_TIMESTAMP
             WHERE ip = ?3",
            params![status, polling_succeeded, device.ip],
        )?;

        let mut current_device = device.clone();
        current_device.id = Some(device_id);
        current_device.status = status.to_string();
        let event = crate::alert::rules::device_status_transition_alert(
            &current_device,
            &previous_status,
            status,
        )
        .filter(|event| send_resolved || event.kind.as_str() != "RESOLVED_DEVICE_OFFLINE");
        if let Some(event) = &event {
            transaction.execute(
                "INSERT INTO alert_events (device_id, alert_type, severity, details, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    device_id,
                    event.kind.as_str(),
                    event.severity.as_str(),
                    event.message,
                    event.occurred_at.to_rfc3339(),
                ],
            )?;
        }
        transaction.commit()?;
        Ok(event)
    }

    pub fn remove_device_by_ip(&self, ip: &str) -> Result<(), AppError> {
        let device = self
            .find_device_by_ip(ip)?
            .ok_or_else(|| AppError::Validation(format!("device {} was not found", ip)))?;
        let device_id = device
            .id
            .ok_or_else(|| AppError::Validation(format!("device {} has no id", ip)))?;

        let transaction = self.connection.unchecked_transaction()?;
        Self::delete_device(&transaction, device_id)?;
        transaction.commit()?;
        Ok(())
    }

    fn delete_device(connection: &rusqlite::Connection, device_id: i64) -> Result<(), AppError> {
        connection.execute(
            "DELETE FROM device_metrics WHERE device_id = ?1",
            params![device_id],
        )?;
        connection.execute(
            "DELETE FROM template_metric_samples WHERE device_id = ?1",
            params![device_id],
        )?;
        connection.execute(
            "DELETE FROM interface_samples WHERE device_id = ?1",
            params![device_id],
        )?;
        connection.execute(
            "DELETE FROM alert_events WHERE device_id = ?1",
            params![device_id],
        )?;
        connection.execute("DELETE FROM devices WHERE id = ?1", params![device_id])?;

        Ok(())
    }

    pub fn list_devices(&self) -> Result<Vec<Device>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, name, ip, community, device_type, status, last_seen_at, created_at, updated_at, display_name, tags FROM devices",
        )?;

        let rows = stmt.query_map([], |row| {
            Ok(Device {
                id: row.get(0)?,
                name: row.get(1)?,
                ip: row.get(2)?,
                community: self.read_community(row.get(3)?, &row.get::<_, String>(2)?)?,
                device_type: row.get(4)?,
                status: row.get(5)?,
                last_seen_at: row.get(6)?,
                created_at: row.get(7)?,
                updated_at: row.get(8)?,
                display_name: row.get(9)?,
                tags: parse_tags(row.get(10)?)?,
            })
        })?;

        let mut devices = Vec::new();
        for item in rows {
            devices.push(item?);
        }

        Ok(devices)
    }

    pub fn dashboard_device_data(
        &self,
        devices: &[Device],
        spike_threshold: u64,
    ) -> Result<HashMap<i64, DashboardDeviceData>, AppError> {
        let device_ids: Vec<i64> = devices.iter().filter_map(|device| device.id).collect();
        if device_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let requested_rows = vec!["(?)"; device_ids.len()].join(",");
        let mut data = HashMap::with_capacity(device_ids.len());
        let devices_by_id: HashMap<i64, &Device> = devices
            .iter()
            .filter_map(|device| device.id.map(|id| (id, device)))
            .collect();
        for device in devices {
            let Some(id) = device.id else { continue };
            data.insert(
                id,
                DashboardDeviceData {
                    community_configured: !device.community.is_empty(),
                    snmp_individual_configured: !device.community.is_empty(),
                    ..Default::default()
                },
            );
        }

        let credentials_sql = format!(
            "SELECT device_id, envelope FROM device_snmp_credentials WHERE device_id IN ({})",
            vec!["?"; device_ids.len()].join(",")
        );
        let mut statement = self.connection.prepare(&credentials_sql)?;
        let rows = statement.query_map(params_from_iter(device_ids.iter()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (device_id, envelope) = row?;
            let device = devices_by_id.get(&device_id).ok_or_else(|| {
                AppError::Database("SNMP credentials reference a missing device".into())
            })?;
            let plaintext = zeroize::Zeroizing::new(self.key.decrypt_string(
                &envelope,
                format!("TracePulse/devices/{}/snmp", device.ip).as_bytes(),
            )?);
            let credentials: crate::snmp::credentials::SnmpCredentials =
                serde_json::from_str(&plaintext)
                    .map_err(|_| AppError::Database("invalid encrypted SNMP credentials".into()))?;
            if let Some(data) = data.get_mut(&device_id) {
                data.community_configured |= credentials.community.is_some();
                data.snmp_individual_configured |= credentials != Default::default();
            }
        }
        drop(statement);

        let mut statement = self
            .connection
            .prepare("SELECT device_id,sys_object_id FROM device_snmp_identity")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, oid) = row?;
            if let Some(data) = data.get_mut(&id) {
                data.sys_object_id = Some(oid);
            }
        }
        drop(statement);

        let metrics_sql = format!(
            "WITH requested(device_id) AS (VALUES {requested_rows}),
             latest(id) AS (
                 SELECT (SELECT metrics.id FROM device_metrics AS metrics
                         WHERE metrics.device_id = requested.device_id
                         ORDER BY metrics.sampled_at DESC, metrics.id DESC LIMIT 1)
                 FROM requested
             )
             SELECT metrics.id, metrics.device_id, metrics.cpu_usage, metrics.memory_usage,
                    metrics.memory_used_bytes, metrics.sampled_at
             FROM device_metrics AS metrics JOIN latest ON latest.id = metrics.id"
        );
        let mut statement = self.connection.prepare(&metrics_sql)?;
        let rows = statement.query_map(params_from_iter(device_ids.iter()), |row| {
            Ok((
                row.get::<_, i64>(1)?,
                DeviceMetrics {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    cpu_usage: row.get::<_, Option<i64>>(2)?.map(|value| value as u32),
                    memory_usage: row.get::<_, Option<i64>>(3)?.map(|value| value as u32),
                    memory_used_bytes: row.get::<_, Option<i64>>(4)?.map(|value| value as u64),
                    sampled_at: row.get(5)?,
                },
            ))
        })?;
        for row in rows {
            let (device_id, metrics) = row?;
            if let Some(device) = data.get_mut(&device_id) {
                device.metrics = Some(metrics);
            }
        }
        drop(statement);

        let interfaces_sql = format!(
            "WITH requested(device_id) AS (VALUES {requested_rows}),
             interface_keys(device_id, if_index) AS (
                 SELECT DISTINCT samples.device_id, samples.if_index
                 FROM interface_samples AS samples JOIN requested USING (device_id)
             ),
             recent_ids(id) AS (
                 SELECT (SELECT samples.id FROM interface_samples AS samples
                         WHERE samples.device_id = keys.device_id AND samples.if_index = keys.if_index
                         ORDER BY samples.sampled_at DESC, samples.id DESC LIMIT 1)
                 FROM interface_keys AS keys
                 UNION ALL
                 SELECT (SELECT samples.id FROM interface_samples AS samples
                         WHERE samples.device_id = keys.device_id AND samples.if_index = keys.if_index
                         ORDER BY samples.sampled_at DESC, samples.id DESC LIMIT 1 OFFSET 1)
                 FROM interface_keys AS keys
             )
             SELECT samples.id, samples.device_id, samples.if_index, samples.if_name, samples.link_status,
                    samples.in_errors, samples.out_errors, samples.in_packets, samples.out_packets,
                    samples.in_discards, samples.out_discards, samples.late_collisions, samples.fcs_errors,
                    samples.alignment_errors, samples.frame_too_longs, samples.internal_mac_receive_errors,
                    samples.rx_optical_power_dbm, samples.in_octets, samples.out_octets,
                    samples.bandwidth_utilization, samples.sampled_at, samples.tx_power_dbm
             FROM interface_samples AS samples JOIN recent_ids ON recent_ids.id = samples.id
             ORDER BY samples.device_id, samples.if_index, samples.sampled_at DESC, samples.id DESC"
        );
        let mut statement = self.connection.prepare(&interfaces_sql)?;
        let rows = statement.query_map(params_from_iter(device_ids.iter()), |row| {
            Ok((
                row.get::<_, i64>(1)?,
                InterfaceSample {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    if_index: row.get(2)?,
                    if_name: row.get(3)?,
                    link_status: row.get(4)?,
                    in_errors: row.get::<_, i64>(5)? as u64,
                    out_errors: row.get::<_, i64>(6)? as u64,
                    in_packets: row.get::<_, i64>(7)? as u64,
                    out_packets: row.get::<_, i64>(8)? as u64,
                    in_discards: row.get::<_, i64>(9)? as u64,
                    out_discards: row.get::<_, i64>(10)? as u64,
                    late_collisions: row.get::<_, i64>(11)? as u64,
                    fcs_errors: row.get::<_, i64>(12)? as u64,
                    alignment_errors: row.get::<_, i64>(13)? as u64,
                    frame_too_longs: row.get::<_, i64>(14)? as u64,
                    internal_mac_receive_errors: row.get::<_, i64>(15)? as u64,
                    rx_optical_power_dbm: row.get(16)?,
                    in_octets: row.get::<_, i64>(17)? as u64,
                    out_octets: row.get::<_, i64>(18)? as u64,
                    bandwidth_utilization: row.get(19)?,
                    sampled_at: row.get(20)?,
                    tx_power_dbm: row.get(21)?,
                },
            ))
        })?;
        for row in rows {
            let (device_id, sample) = row?;
            if let Some(device) = data.get_mut(&device_id) {
                device
                    .interfaces
                    .entry(sample.if_index)
                    .or_default()
                    .push(sample);
            }
        }
        drop(statement);

        for device in data.values_mut() {
            device.error_spike = device.interfaces.values().any(|history| {
                let [latest, previous, ..] = history.as_slice() else {
                    return false;
                };
                let total_delta = counter32_delta(previous.in_errors, latest.in_errors)
                    + counter32_delta(previous.out_errors, latest.out_errors)
                    + counter32_delta(previous.in_discards, latest.in_discards)
                    + counter32_delta(previous.out_discards, latest.out_discards);
                total_delta >= spike_threshold
            });
        }

        Ok(data)
    }

    fn protect_community(&self, ip: &str, value: &str) -> Result<String, AppError> {
        if value == crate::crypto::MASK {
            return Err(AppError::Validation(
                "masked credentials cannot be saved".into(),
            ));
        }
        if value.is_empty()
            && let Some(envelope) = self
                .connection
                .query_row("SELECT community FROM devices WHERE ip=?1", [ip], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
        {
            self.key
                .decrypt(&envelope, super::credentials::context(ip).as_bytes())?;
            return Ok(envelope);
        }
        self.key
            .encrypt(value.as_bytes(), super::credentials::context(ip).as_bytes())
    }

    pub fn device_snmp_credentials(
        &self,
        ip: &str,
    ) -> Result<crate::snmp::credentials::SnmpCredentials, AppError> {
        let envelope: Option<String> = self.connection.query_row(
            "SELECT envelope FROM device_snmp_credentials JOIN devices ON devices.id=device_id WHERE ip=?1",
            [ip], |row| row.get(0),
        ).optional()?;
        match envelope {
            None => Ok(Default::default()),
            Some(envelope) => {
                let plaintext = zeroize::Zeroizing::new(self.key.decrypt_string(
                    &envelope,
                    format!("TracePulse/devices/{ip}/snmp").as_bytes(),
                )?);
                serde_json::from_str(&plaintext)
                    .map_err(|_| AppError::Database("invalid encrypted SNMP credentials".into()))
            }
        }
    }

    pub fn set_device_snmp_credentials(
        &self,
        ids: &[i64],
        mut credentials: crate::snmp::credentials::SnmpCredentials,
    ) -> Result<(), AppError> {
        credentials.normalize()?;
        let devices = self.list_devices()?;
        let selected = crate::device::metadata::selected_devices(ids, &devices)?;
        let transaction = self.connection.unchecked_transaction()?;
        for device in selected {
            let plaintext = zeroize::Zeroizing::new(
                serde_json::to_string(&credentials)
                    .map_err(|_| AppError::Validation("invalid SNMP credentials".into()))?,
            );
            let envelope = self.key.encrypt(
                plaintext.as_bytes(),
                format!("TracePulse/devices/{}/snmp", device.ip).as_bytes(),
            )?;
            self.connection.execute(
                "INSERT INTO device_snmp_credentials(device_id,envelope) VALUES(?1,?2) ON CONFLICT(device_id) DO UPDATE SET envelope=excluded.envelope",
                params![device.id, envelope],
            )?;
            let empty = self
                .key
                .encrypt(b"", super::credentials::context(&device.ip).as_bytes())?;
            self.connection.execute(
                "UPDATE devices SET community=?1, updated_at=CURRENT_TIMESTAMP WHERE id=?2",
                params![empty, device.id],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn resolved_snmp_config(
        &self,
        ip: &str,
        global: &crate::config::SnmpConfig,
        legacy: &str,
    ) -> Result<crate::config::SnmpConfig, AppError> {
        let mut config = global.clone();
        config.credentials = self.device_snmp_credentials(ip)?.resolve(global, legacy);
        config.credentials.validate_resolved()?;
        config.default_community = config.credentials.community.clone().unwrap_or_default();
        Ok(config)
    }

    fn read_community(&self, value: String, ip: &str) -> rusqlite::Result<String> {
        self.key
            .decrypt_string(&value, super::credentials::context(ip).as_bytes())
            .map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
    }

    pub fn update_device_metadata(
        &self,
        ip: &str,
        metadata: crate::device::metadata::DeviceMetadata,
    ) -> Result<(), AppError> {
        let metadata = metadata.normalize()?;
        let tags = serde_json::to_string(&metadata.tags)
            .map_err(|error| AppError::Database(error.to_string()))?;
        let changed = self.connection.execute(
            "UPDATE devices SET display_name = ?1, tags = ?2, updated_at = CURRENT_TIMESTAMP WHERE ip = ?3",
            params![metadata.display_name, tags, ip],
        )?;
        if changed != 1 {
            return Err(AppError::Validation(format!("device {ip} was not found")));
        }
        Ok(())
    }

    pub fn bulk_rename(
        &self,
        request: &crate::device::metadata::BulkRename,
        preview: bool,
    ) -> Result<Vec<crate::device::metadata::RenameItem>, AppError> {
        let transaction = self.connection.unchecked_transaction()?;
        let plan = crate::device::metadata::rename_plan(request, &self.list_devices()?)?;
        if !preview {
            for item in &plan {
                let changed = transaction.execute(
                    "UPDATE devices SET display_name = ?1, updated_at = CURRENT_TIMESTAMP WHERE id = ?2",
                    params![item.display_name, item.id],
                )?;
                if changed != 1 {
                    return Err(AppError::Database(format!(
                        "device {} disappeared during rename",
                        item.id
                    )));
                }
            }
        }
        transaction.commit()?;
        Ok(plan)
    }

    pub fn bulk_action(
        &self,
        request: &crate::device::metadata::BulkAction,
    ) -> Result<usize, AppError> {
        use crate::device::metadata::{BulkAction, DeviceMetadata, selected_devices};
        let transaction = self.connection.unchecked_transaction()?;
        let devices = self.list_devices()?;
        let ids = match request {
            BulkAction::AddTags { device_ids, .. } | BulkAction::Unregister { device_ids } => {
                device_ids
            }
        };
        let selected = selected_devices(ids, &devices)?;
        match request {
            BulkAction::AddTags { tags, .. } => {
                let additions = DeviceMetadata {
                    display_name: None,
                    tags: tags.clone(),
                }
                .normalize()?
                .tags;
                if additions.is_empty() {
                    return Err(AppError::Validation("at least one tag is required".into()));
                }
                for device in &selected {
                    let mut merged = device.tags.clone();
                    for tag in &additions {
                        if !merged.contains(tag) {
                            merged.push(tag.clone());
                        }
                    }
                    self.update_device_metadata(
                        &device.ip,
                        DeviceMetadata {
                            display_name: device.display_name.clone(),
                            tags: merged,
                        },
                    )?;
                }
            }
            BulkAction::Unregister { .. } => {
                for id in ids {
                    Self::delete_device(&transaction, *id)?;
                }
            }
        }
        transaction.commit()?;
        Ok(selected.len())
    }

    pub fn count_rows(&self, table: &str) -> Result<i64, AppError> {
        let table = match table {
            "devices"
            | "interface_samples"
            | "alert_events"
            | "device_metrics"
            | "template_metric_samples" => table,
            _ => return Err(AppError::Validation(format!("unsupported table {}", table))),
        };

        let sql = format!("SELECT COUNT(*) FROM {table}");
        let count = self
            .connection
            .query_row(&sql, [], |row| row.get::<_, i64>(0))?;
        Ok(count)
    }

    pub fn save_sample(&self, sample: &InterfaceSample) -> Result<i64, AppError> {
        let id = self.connection.execute(
            "INSERT INTO interface_samples (device_id, if_index, if_name, link_status, in_errors, out_errors, in_packets, out_packets, in_discards, out_discards, late_collisions, fcs_errors, alignment_errors, frame_too_longs, internal_mac_receive_errors, rx_optical_power_dbm, in_octets, out_octets, bandwidth_utilization, sampled_at, tx_power_dbm)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
            params![
                sample.device_id,
                sample.if_index,
                sample.if_name,
                sample.link_status,
                sample.in_errors,
                sample.out_errors,
                sample.in_packets,
                sample.out_packets,
                sample.in_discards,
                sample.out_discards,
                sample.late_collisions,
                sample.fcs_errors,
                sample.alignment_errors,
                sample.frame_too_longs,
                sample.internal_mac_receive_errors,
                sample.rx_optical_power_dbm,
                sample.in_octets,
                sample.out_octets,
                sample.bandwidth_utilization,
                sample.sampled_at,
                sample.tx_power_dbm,
            ],
        )?;

        Ok(id as i64)
    }

    pub fn save_flow_record(&self, flow: &FlowRecord) -> Result<i64, AppError> {
        let id = self.connection.execute(
            "INSERT INTO flow_records (exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol, bytes, packets, ingress_if_index, egress_if_index, tcp_flags, sampling_rate, dscp, bgp_next_hop, observed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                flow.exporter_ip,
                flow.source_ip,
                flow.destination_ip,
                flow.source_port,
                flow.destination_port,
                flow.protocol,
                flow.bytes,
                flow.packets,
                flow.ingress_if_index,
                flow.egress_if_index,
                flow.tcp_flags,
                flow.sampling_rate,
                flow.dscp,
                flow.bgp_next_hop.map(|value| value.to_string()),
                flow.observed_at,
            ],
        )?;
        let bucket = flow
            .observed_at
            .get(..16)
            .map(|value| format!("{value}:00Z"))
            .unwrap_or_else(|| flow.observed_at.clone());
        self.connection.execute(
            "INSERT INTO aggregated_conversations_1m_v2 (bucket_start, exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol, bytes, packets, tcp_flags, ingress_if_index, egress_if_index)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(bucket_start, exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol) DO UPDATE SET
                 bytes = bytes + excluded.bytes,
                 packets = packets + excluded.packets,
                 tcp_flags = tcp_flags | excluded.tcp_flags,
                 ingress_if_index = COALESCE(excluded.ingress_if_index, ingress_if_index),
                 egress_if_index = COALESCE(excluded.egress_if_index, egress_if_index)",
            params![bucket, flow.exporter_ip, flow.source_ip, flow.destination_ip, flow.source_port, flow.destination_port, flow.protocol, flow.bytes, flow.packets, flow.tcp_flags, flow.ingress_if_index, flow.egress_if_index],
        )?;
        Ok(id as i64)
    }

    pub fn aggregate_flow_records_1m(&self, records: &[FlowRecord]) -> Result<(), AppError> {
        let mut buckets: HashMap<(String, String), (u64, u64, u64)> = HashMap::new();
        for flow in records {
            let bucket = flow
                .observed_at
                .get(..16)
                .map(|value| format!("{value}:00Z"))
                .unwrap_or_else(|| flow.observed_at.clone());
            let entry = buckets.entry((bucket, flow.protocol.clone())).or_default();
            entry.0 = entry.0.saturating_add(flow.bytes);
            entry.1 = entry.1.saturating_add(flow.packets);
            entry.2 = entry.2.saturating_add(1);
        }

        for ((bucket, protocol), (bytes, packets, flow_count)) in buckets {
            self.connection.execute(
                "INSERT INTO aggregated_flows_1m (bucket_start, protocol, bytes, packets, flow_count)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(bucket_start, protocol) DO UPDATE SET
                     bytes = bytes + excluded.bytes,
                     packets = packets + excluded.packets,
                     flow_count = flow_count + excluded.flow_count",
                params![bucket, protocol, bytes, packets, flow_count],
            )?;
        }
        Ok(())
    }

    pub fn protocol_shares(&self, limit_seconds: i64) -> Result<Vec<ProtocolShare>, AppError> {
        if limit_seconds > 300 {
            let mut stmt = self.connection.prepare(
                "SELECT protocol, SUM(bytes), SUM(packets), SUM(bytes) * 8.0 / MAX(1, ?1), SUM(packets) * 1.0 / MAX(1, ?1), SUM(bytes) * 100.0 / MAX(1, (SELECT SUM(bytes) FROM aggregated_flows_1m WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds'))) FROM aggregated_flows_1m WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds') GROUP BY protocol ORDER BY SUM(bytes) DESC",
            )?;
            let rows = stmt
                .query_map(params![limit_seconds], |row| {
                    Ok(ProtocolShare {
                        protocol: row.get(0)?,
                        bytes: row.get::<_, i64>(1)?.max(0) as u64,
                        bps: row.get(3)?,
                        pps: row.get(4)?,
                        percentage: row.get(5)?,
                    })
                })
                .map_err(AppError::from)?
                .filter_map(|row| row.ok())
                .collect();
            return Ok(rows);
        }
        let mut stmt = self.connection.prepare(
                "SELECT protocol, SUM(bytes), SUM(packets), SUM(bytes) * 8.0 / MAX(1, ?1),
                    SUM(packets) * 1.0 / MAX(1, ?1),
                    SUM(bytes) * 100.0 / MAX(1, (SELECT SUM(bytes) FROM flow_records WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')))
             FROM flow_records
             WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')
             GROUP BY protocol ORDER BY SUM(bytes) DESC",
        )?;
        let rows = stmt
            .query_map(params![limit_seconds], |row| {
                Ok(ProtocolShare {
                    protocol: row.get(0)?,
                    bytes: row.get::<_, i64>(1)? as u64,
                    bps: row.get(3)?,
                    pps: row.get(4)?,
                    percentage: row.get(5)?,
                })
            })?
            .filter_map(|row| row.ok())
            .collect();
        Ok(rows)
    }

    pub fn protocol_shares_for_context(
        &self,
        limit_seconds: i64,
        exporter_ip: Option<&str>,
        if_index: Option<i32>,
    ) -> Result<Vec<ProtocolShare>, AppError> {
        if limit_seconds > 300 {
            let mut stmt = self.connection.prepare(
                "SELECT protocol, SUM(bytes), SUM(packets), SUM(bytes) * 8.0 / MAX(1, ?1),
                        SUM(packets) * 1.0 / MAX(1, ?1),
                        SUM(bytes) * 100.0 / MAX(1, (SELECT SUM(bytes) FROM aggregated_conversations_1m_v2
                            WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')
                              AND (?2 IS NULL OR exporter_ip = ?2)
                              AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3)))
                 FROM aggregated_conversations_1m_v2
                 WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')
                   AND (?2 IS NULL OR exporter_ip = ?2)
                   AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3)
                 GROUP BY protocol ORDER BY SUM(bytes) DESC",
            )?;
            let rows = stmt
                .query_map(params![limit_seconds, exporter_ip, if_index], |row| {
                    Ok(ProtocolShare {
                        protocol: row.get(0)?,
                        bytes: row.get::<_, i64>(1)?.max(0) as u64,
                        bps: row.get(3)?,
                        pps: row.get(4)?,
                        percentage: row.get(5)?,
                    })
                })?
                .filter_map(|row| row.ok())
                .collect();
            return Ok(rows);
        }
        let mut stmt = self.connection.prepare(
            "SELECT protocol, SUM(bytes), SUM(packets), SUM(bytes) * 8.0 / MAX(1, ?1),
                    SUM(packets) * 1.0 / MAX(1, ?1),
                    SUM(bytes) * 100.0 / MAX(1, (SELECT SUM(bytes) FROM flow_records
                        WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')
                          AND (?2 IS NULL OR exporter_ip = ?2)
                          AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3)))
             FROM flow_records
             WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')
               AND (?2 IS NULL OR exporter_ip = ?2)
               AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3)
             GROUP BY protocol ORDER BY SUM(bytes) DESC",
        )?;
        let rows = stmt
            .query_map(params![limit_seconds, exporter_ip, if_index], |row| {
                Ok(ProtocolShare {
                    protocol: row.get(0)?,
                    bytes: row.get::<_, i64>(1)?.max(0) as u64,
                    bps: row.get(3)?,
                    pps: row.get(4)?,
                    percentage: row.get(5)?,
                })
            })?
            .filter_map(|row| row.ok())
            .collect();
        Ok(rows)
    }

    pub fn top_talkers(
        &self,
        limit_seconds: i64,
        limit: usize,
    ) -> Result<Vec<TopTalker>, AppError> {
        if limit_seconds > 300 {
            let mut stmt = self.connection.prepare(
                "WITH grouped AS (
                    SELECT exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol,
                           SUM(bytes) AS total_bytes, SUM(packets) AS total_packets,
                           MAX(ingress_if_index) AS ingress_if_index,
                           MAX(egress_if_index) AS egress_if_index,
                           MAX(tcp_flags) AS tcp_flags
                    FROM aggregated_conversations_1m_v2
                    WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')
                    GROUP BY exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol
                )
                SELECT g.exporter_ip, g.source_ip, g.destination_ip, g.source_port, g.destination_port, g.protocol,
                       g.total_bytes, g.total_packets, g.total_bytes * 8 / MAX(1, ?1),
                       g.ingress_if_index, g.egress_if_index, g.tcp_flags,
                       (SELECT i.if_name FROM interface_samples i JOIN devices d ON d.id = i.device_id
                        WHERE d.ip = g.exporter_ip AND i.if_index = g.ingress_if_index
                        ORDER BY i.sampled_at DESC LIMIT 1),
                       (SELECT i.if_name FROM interface_samples i JOIN devices d ON d.id = i.device_id
                        WHERE d.ip = g.exporter_ip AND i.if_index = g.egress_if_index
                        ORDER BY i.sampled_at DESC LIMIT 1)
                FROM grouped g
                ORDER BY g.total_bytes DESC LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(params![limit_seconds, limit as i64], |row| {
                    let protocol: String = row.get(5)?;
                    let destination_port = row.get::<_, i64>(4)? as u16;
                    let packets = row.get::<_, i64>(7)?.max(0) as u64;
                    Ok(TopTalker {
                        source_ip: row.get(1)?,
                        destination_ip: row.get(2)?,
                        source_port: row.get::<_, i64>(3)? as u16,
                        destination_port,
                        app_name: application_name(protocol.clone(), destination_port),
                        protocol,
                        bytes: row.get::<_, i64>(6)?.max(0) as u64,
                        packets,
                        pps: packets / limit_seconds.max(1) as u64,
                        bps: row.get::<_, i64>(8)?.max(0) as u64,
                        ingress_if_index: row.get::<_, Option<i64>>(9)?.map(|value| value as u32),
                        egress_if_index: row.get::<_, Option<i64>>(10)?.map(|value| value as u32),
                        tcp_flags: row.get::<_, i64>(11)?.min(u8::MAX as i64) as u8,
                        ingress_if_name: row.get(12)?,
                        egress_if_name: row.get(13)?,
                    })
                })?
                .filter_map(|row| row.ok())
                .collect();
            return Ok(rows);
        }
        let mut stmt = self.connection.prepare(
                "SELECT source_ip, destination_ip, source_port, destination_port, protocol,
                    SUM(bytes), SUM(packets), SUM(bytes) * 8 / MAX(1, ?1),
                    MAX(ingress_if_index), MAX(egress_if_index), MAX(tcp_flags),
                    NULL, NULL
             FROM flow_records
             WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')
             GROUP BY exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol
             ORDER BY SUM(bytes) DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![limit_seconds, limit as i64], |row| {
                Ok(TopTalker {
                    source_ip: row.get(0)?,
                    destination_ip: row.get(1)?,
                    source_port: row.get::<_, i64>(2)? as u16,
                    destination_port: row.get::<_, i64>(3)? as u16,
                    protocol: row.get(4)?,
                    bytes: row.get::<_, i64>(5)? as u64,
                    packets: row.get::<_, i64>(6)? as u64,
                    pps: row.get::<_, i64>(6)? as u64 / limit_seconds.max(1) as u64,
                    bps: row.get::<_, i64>(7)? as u64,
                    app_name: application_name(row.get(4)?, row.get::<_, i64>(3)? as u16),
                    ingress_if_index: row.get::<_, Option<i64>>(8)?.map(|value| value as u32),
                    egress_if_index: row.get::<_, Option<i64>>(9)?.map(|value| value as u32),
                    tcp_flags: row.get::<_, i64>(10)?.min(u8::MAX as i64) as u8,
                    ingress_if_name: row.get(11)?,
                    egress_if_name: row.get(12)?,
                })
            })?
            .filter_map(|row| row.ok())
            .collect();
        Ok(rows)
    }

    pub fn top_talkers_for_context(
        &self,
        limit_seconds: i64,
        limit: usize,
        exporter_ip: Option<&str>,
        if_index: Option<i32>,
        sort_key: &str,
    ) -> Result<Vec<TopTalker>, AppError> {
        let order_by = match sort_key {
            "pps" => "total_packets",
            "bytes" => "total_bytes",
            _ => "total_bytes",
        };
        if limit_seconds > 300 {
            let sql = format!(
                "WITH grouped AS (
                    SELECT exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol,
                           SUM(bytes) AS total_bytes, SUM(packets) AS total_packets,
                           MAX(ingress_if_index) AS ingress_if_index, MAX(egress_if_index) AS egress_if_index,
                           MAX(tcp_flags) AS tcp_flags
                    FROM aggregated_conversations_1m_v2
                    WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')
                      AND (?3 IS NULL OR exporter_ip = ?3)
                      AND (?4 IS NULL OR ingress_if_index = ?4 OR egress_if_index = ?4)
                    GROUP BY exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol
                )
                SELECT g.exporter_ip, g.source_ip, g.destination_ip, g.source_port, g.destination_port, g.protocol,
                       g.total_bytes, g.total_packets, g.total_bytes * 8 / MAX(1, ?1),
                       g.ingress_if_index, g.egress_if_index, g.tcp_flags,
                       (SELECT i.if_name FROM interface_samples i JOIN devices d ON d.id = i.device_id
                        WHERE d.ip = g.exporter_ip AND i.if_index = g.ingress_if_index
                        ORDER BY i.sampled_at DESC LIMIT 1),
                       (SELECT i.if_name FROM interface_samples i JOIN devices d ON d.id = i.device_id
                        WHERE d.ip = g.exporter_ip AND i.if_index = g.egress_if_index
                        ORDER BY i.sampled_at DESC LIMIT 1)
                FROM grouped g ORDER BY g.{order_by} DESC LIMIT ?2"
            );
            let mut stmt = self.connection.prepare(&sql)?;
            let rows = stmt
                .query_map(
                    params![limit_seconds, limit as i64, exporter_ip, if_index],
                    |row| {
                        let protocol: String = row.get(5)?;
                        let destination_port = row.get::<_, i64>(4)? as u16;
                        let packets = row.get::<_, i64>(7)?.max(0) as u64;
                        Ok(TopTalker {
                            source_ip: row.get(1)?,
                            destination_ip: row.get(2)?,
                            source_port: row.get::<_, i64>(3)? as u16,
                            destination_port,
                            app_name: application_name(protocol.clone(), destination_port),
                            protocol,
                            bytes: row.get::<_, i64>(6)?.max(0) as u64,
                            packets,
                            pps: packets / limit_seconds.max(1) as u64,
                            bps: row.get::<_, i64>(8)?.max(0) as u64,
                            ingress_if_index: row
                                .get::<_, Option<i64>>(9)?
                                .map(|value| value as u32),
                            egress_if_index: row
                                .get::<_, Option<i64>>(10)?
                                .map(|value| value as u32),
                            tcp_flags: row.get::<_, i64>(11)?.min(u8::MAX as i64) as u8,
                            ingress_if_name: row.get(12)?,
                            egress_if_name: row.get(13)?,
                        })
                    },
                )?
                .filter_map(|row| row.ok())
                .collect();
            return Ok(rows);
        }
        let sql = format!(
                        "WITH grouped AS (
                                        SELECT exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol,
                                                     SUM(bytes) AS total_bytes, SUM(packets) AS total_packets,
                                                     MAX(ingress_if_index) AS ingress_if_index,
                                                     MAX(egress_if_index) AS egress_if_index,
                                                     MAX(tcp_flags) AS tcp_flags
                                        FROM flow_records
                                        WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')
                                            AND (?3 IS NULL OR exporter_ip = ?3)
                                            AND (?4 IS NULL OR ingress_if_index = ?4 OR egress_if_index = ?4)
                                        GROUP BY exporter_ip, source_ip, destination_ip, source_port, destination_port, protocol
                                )
                                SELECT g.exporter_ip, g.source_ip, g.destination_ip, g.source_port, g.destination_port, g.protocol,
                                             g.total_bytes, g.total_packets, g.total_bytes * 8 / MAX(1, ?1),
                                             g.ingress_if_index, g.egress_if_index, g.tcp_flags,
                                             (SELECT i.if_name FROM interface_samples i JOIN devices d ON d.id = i.device_id
                                                WHERE d.ip = g.exporter_ip AND i.if_index = g.ingress_if_index
                                                ORDER BY i.sampled_at DESC LIMIT 1),
                                             (SELECT i.if_name FROM interface_samples i JOIN devices d ON d.id = i.device_id
                                                WHERE d.ip = g.exporter_ip AND i.if_index = g.egress_if_index
                                                ORDER BY i.sampled_at DESC LIMIT 1)
                                FROM grouped g
                                ORDER BY g.{order_by} DESC LIMIT ?2"
        );
        let mut stmt = self.connection.prepare(&sql)?;
        let rows = stmt
            .query_map(
                params![limit_seconds, limit as i64, exporter_ip, if_index],
                |row| {
                    Ok(TopTalker {
                        source_ip: row.get(1)?,
                        destination_ip: row.get(2)?,
                        source_port: row.get::<_, i64>(3)? as u16,
                        destination_port: row.get::<_, i64>(4)? as u16,
                        protocol: row.get(5)?,
                        bytes: row.get::<_, i64>(6)?.max(0) as u64,
                        packets: row.get::<_, i64>(7)?.max(0) as u64,
                        pps: row.get::<_, i64>(7)?.max(0) as u64 / limit_seconds.max(1) as u64,
                        bps: row.get::<_, i64>(8)?.max(0) as u64,
                        app_name: application_name(row.get(5)?, row.get::<_, i64>(4)? as u16),
                        ingress_if_index: row.get::<_, Option<i64>>(9)?.map(|value| value as u32),
                        egress_if_index: row.get::<_, Option<i64>>(10)?.map(|value| value as u32),
                        tcp_flags: row.get::<_, i64>(11)?.min(u8::MAX as i64) as u8,
                        ingress_if_name: row.get(12)?,
                        egress_if_name: row.get(13)?,
                    })
                },
            )?
            .filter_map(|row| row.ok())
            .collect();
        Ok(rows)
    }

    pub fn flow_applications_for_context(
        &self,
        limit_seconds: i64,
        limit: usize,
        exporter_ip: Option<&str>,
        if_index: Option<i32>,
    ) -> Result<Vec<FlowApplicationShare>, AppError> {
        if limit_seconds > 300 {
            let total: i64 = self.connection.query_row(
                "SELECT COALESCE(SUM(bytes), 0) FROM aggregated_conversations_1m_v2
                 WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')
                   AND (?2 IS NULL OR exporter_ip = ?2)
                   AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3)",
                params![limit_seconds, exporter_ip, if_index],
                |row| row.get(0),
            )?;
            let mut stmt = self.connection.prepare(
                "SELECT protocol, destination_port, SUM(bytes) FROM aggregated_conversations_1m_v2
                 WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')
                   AND (?2 IS NULL OR exporter_ip = ?2)
                   AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3)
                 GROUP BY protocol, destination_port ORDER BY SUM(bytes) DESC LIMIT ?4",
            )?;
            let rows = stmt
                .query_map(
                    params![limit_seconds, exporter_ip, if_index, limit as i64],
                    |row| {
                        let protocol: String = row.get(0)?;
                        let port = row.get::<_, i64>(1)? as u16;
                        let bytes = row.get::<_, i64>(2)?.max(0) as u64;
                        Ok(FlowApplicationShare {
                            app_name: application_name(protocol, port),
                            bytes,
                            percentage: bytes as f64 * 100.0 / total.max(1) as f64,
                            bps: bytes as f64 * 8.0 / limit_seconds.max(1) as f64,
                        })
                    },
                )?
                .filter_map(|row| row.ok())
                .collect();
            return Ok(rows);
        }
        let mut stmt = self.connection.prepare(
            "SELECT CASE WHEN destination_port = 443 THEN 'HTTPS' WHEN destination_port = 53 THEN 'DNS'
                    WHEN destination_port = 161 THEN 'SNMP' ELSE protocol END,
                    SUM(bytes), SUM(bytes) * 100.0 / MAX(1, (SELECT SUM(bytes) FROM flow_records
                        WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')
                          AND (?2 IS NULL OR exporter_ip = ?2)
                          AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3))),
                    SUM(bytes) * 8.0 / MAX(1, ?1), destination_port, protocol
             FROM flow_records
             WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')
               AND (?2 IS NULL OR exporter_ip = ?2)
               AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3)
             GROUP BY protocol, destination_port
             ORDER BY SUM(bytes) DESC LIMIT ?4",
        )?;
        let rows = stmt
            .query_map(
                params![limit_seconds, exporter_ip, if_index, limit as i64],
                |row| {
                    Ok(FlowApplicationShare {
                        app_name: row.get(0)?,
                        bytes: row.get::<_, i64>(1)?.max(0) as u64,
                        percentage: row.get(2)?,
                        bps: row.get(3)?,
                    })
                },
            )?
            .filter_map(|row| row.ok())
            .collect();
        Ok(rows)
    }

    pub fn flow_summary(&self, limit_seconds: i64) -> Result<FlowSummary, AppError> {
        if limit_seconds > 300 {
            let (bytes, packets): (i64, i64) = self.connection.query_row(
                "SELECT COALESCE(SUM(bytes),0), COALESCE(SUM(packets),0) FROM aggregated_flows_1m WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')",
                params![limit_seconds], |row| Ok((row.get(0)?, row.get(1)?))
            )?;
            let top_protocol = self.connection.query_row(
                "SELECT protocol FROM aggregated_flows_1m WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds') GROUP BY protocol ORDER BY SUM(bytes) DESC LIMIT 1",
                params![limit_seconds], |row| row.get::<_, String>(0)
            ).unwrap_or_else(|_| "-".to_string());
            return Ok(FlowSummary {
                total_bps: bytes.max(0) as f64 * 8.0 / limit_seconds as f64,
                total_pps: packets.max(0) as f64 / limit_seconds as f64,
                active_flows: packets.max(0) as u64,
                top_protocol,
            });
        }
        let (bytes, packets, active): (i64, i64, i64) = self.connection.query_row(
            "SELECT COALESCE(SUM(bytes),0), COALESCE(SUM(packets),0), COUNT(*) FROM flow_records WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')",
            params![limit_seconds],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let top_protocol = self.connection.query_row(
            "SELECT protocol FROM flow_records WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds') GROUP BY protocol ORDER BY SUM(bytes) DESC LIMIT 1",
            params![limit_seconds],
            |row| row.get::<_, String>(0),
        ).unwrap_or_else(|_| "-".to_string());
        Ok(FlowSummary {
            total_bps: bytes.max(0) as f64 * 8.0 / limit_seconds.max(1) as f64,
            total_pps: packets.max(0) as f64 / limit_seconds.max(1) as f64,
            active_flows: active.max(0) as u64,
            top_protocol,
        })
    }

    pub fn flow_summary_for_context(
        &self,
        limit_seconds: i64,
        exporter_ip: Option<&str>,
        if_index: Option<i32>,
    ) -> Result<(FlowSummary, u64), AppError> {
        if limit_seconds > 300 {
            let (bytes, packets, active, exporters): (i64, i64, i64, i64) = self.connection.query_row(
                "SELECT COALESCE(SUM(bytes),0), COALESCE(SUM(packets),0), COUNT(*), COUNT(DISTINCT exporter_ip)
                 FROM aggregated_conversations_1m_v2
                 WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')
                   AND (?2 IS NULL OR exporter_ip = ?2)
                   AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3)",
                params![limit_seconds, exporter_ip, if_index],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?),)
            )?;
            return Ok((
                FlowSummary {
                    total_bps: bytes.max(0) as f64 * 8.0 / limit_seconds.max(1) as f64,
                    total_pps: packets.max(0) as f64 / limit_seconds.max(1) as f64,
                    active_flows: active.max(0) as u64,
                    top_protocol: "-".to_string(),
                },
                exporters.max(0) as u64,
            ));
        }
        let (bytes, packets, active, exporters): (i64, i64, i64, i64) = self.connection.query_row(
            "SELECT COALESCE(SUM(bytes),0), COALESCE(SUM(packets),0), COUNT(*), COUNT(DISTINCT exporter_ip)
             FROM flow_records
             WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')
               AND (?2 IS NULL OR exporter_ip = ?2)
               AND (?3 IS NULL OR ingress_if_index = ?3 OR egress_if_index = ?3)",
            params![limit_seconds, exporter_ip, if_index],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?),)
        )?;
        Ok((
            FlowSummary {
                total_bps: bytes.max(0) as f64 * 8.0 / limit_seconds.max(1) as f64,
                total_pps: packets.max(0) as f64 / limit_seconds.max(1) as f64,
                active_flows: active.max(0) as u64,
                top_protocol: "-".to_string(),
            },
            exporters.max(0) as u64,
        ))
    }

    pub fn flow_applications(
        &self,
        limit_seconds: i64,
        limit: usize,
    ) -> Result<Vec<FlowApplicationShare>, AppError> {
        if limit_seconds > 300 {
            let total: i64 = self.connection.query_row("SELECT COALESCE(SUM(bytes),0) FROM aggregated_conversations_1m_v2 WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')", params![limit_seconds], |row| row.get(0))?;
            let mut stmt = self.connection.prepare("SELECT protocol, destination_port, SUM(bytes) FROM aggregated_conversations_1m_v2 WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds') GROUP BY protocol, destination_port ORDER BY SUM(bytes) DESC LIMIT ?2")?;
            let rows = stmt
                .query_map(params![limit_seconds, limit as i64], |row| {
                    let protocol: String = row.get(0)?;
                    let port = row.get::<_, i64>(1)? as u16;
                    let bytes = row.get::<_, i64>(2)?.max(0) as u64;
                    Ok(FlowApplicationShare {
                        app_name: application_name(protocol, port),
                        bytes,
                        percentage: bytes as f64 * 100.0 / total.max(1) as f64,
                        bps: bytes as f64 * 8.0 / limit_seconds as f64,
                    })
                })?
                .filter_map(|row| row.ok())
                .collect();
            return Ok(rows);
        }
        let total: i64 = self.connection.query_row(
            "SELECT COALESCE(SUM(bytes),0) FROM flow_records WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')",
            params![limit_seconds], |row| row.get(0))?;
        let mut stmt = self.connection.prepare(
            "SELECT protocol, destination_port, SUM(bytes) FROM flow_records WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds') GROUP BY protocol, destination_port ORDER BY SUM(bytes) DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![limit_seconds, limit as i64], |row| {
                let protocol: String = row.get(0)?;
                let port: u16 = row.get::<_, i64>(1)? as u16;
                let bytes = row.get::<_, i64>(2)?.max(0) as u64;
                Ok(FlowApplicationShare {
                    app_name: application_name(protocol, port),
                    bytes,
                    percentage: bytes as f64 * 100.0 / total.max(1) as f64,
                    bps: bytes as f64 * 8.0 / limit_seconds.max(1) as f64,
                })
            })?
            .filter_map(|row| row.ok())
            .collect();
        Ok(rows)
    }

    pub fn flow_endpoints(
        &self,
        limit_seconds: i64,
        source: bool,
        limit: usize,
    ) -> Result<Vec<FlowEndpointShare>, AppError> {
        if limit_seconds > 300 {
            let total: i64 = self.connection.query_row("SELECT COALESCE(SUM(bytes),0) FROM aggregated_conversations_1m_v2 WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds')", params![limit_seconds], |row| row.get(0))?;
            let column = if source {
                "source_ip"
            } else {
                "destination_ip"
            };
            let sql = format!(
                "SELECT {column}, SUM(bytes) FROM aggregated_conversations_1m_v2 WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds') GROUP BY {column} ORDER BY SUM(bytes) DESC LIMIT ?2"
            );
            let mut stmt = self.connection.prepare(&sql)?;
            let rows = stmt
                .query_map(params![limit_seconds, limit as i64], |row| {
                    let bytes = row.get::<_, i64>(1)?.max(0) as u64;
                    Ok(FlowEndpointShare {
                        ip: row.get(0)?,
                        bps: bytes as f64 * 8.0 / limit_seconds as f64,
                        percentage: bytes as f64 * 100.0 / total.max(1) as f64,
                    })
                })?
                .filter_map(|row| row.ok())
                .collect();
            return Ok(rows);
        }
        let total: i64 = self.connection.query_row("SELECT COALESCE(SUM(bytes),0) FROM flow_records WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds')", params![limit_seconds], |row| row.get(0))?;
        let column = if source {
            "source_ip"
        } else {
            "destination_ip"
        };
        let sql = format!(
            "SELECT {column}, SUM(bytes) FROM flow_records WHERE datetime(observed_at) >= datetime('now', '-' || ?1 || ' seconds') GROUP BY {column} ORDER BY SUM(bytes) DESC LIMIT ?2"
        );
        let mut stmt = self.connection.prepare(&sql)?;
        let rows = stmt
            .query_map(params![limit_seconds, limit as i64], |row| {
                let bytes = row.get::<_, i64>(1)?.max(0) as u64;
                Ok(FlowEndpointShare {
                    ip: row.get(0)?,
                    bps: bytes as f64 * 8.0 / limit_seconds.max(1) as f64,
                    percentage: bytes as f64 * 100.0 / total.max(1) as f64,
                })
            })?
            .filter_map(|row| row.ok())
            .collect();
        Ok(rows)
    }

    pub fn flow_timeseries(&self, limit_seconds: i64) -> Result<Vec<FlowTimeseries>, AppError> {
        let mut stmt = self.connection.prepare("SELECT bucket_start, protocol, SUM(bytes) FROM aggregated_flows_1m WHERE datetime(bucket_start) >= datetime('now', '-' || ?1 || ' seconds') GROUP BY bucket_start, protocol ORDER BY datetime(bucket_start)")?;
        let mut by_time: std::collections::BTreeMap<String, (f64, f64, f64)> =
            std::collections::BTreeMap::new();
        for row in stmt
            .query_map(params![limit_seconds], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?.max(0) as f64,
                ))
            })?
            .filter_map(|row| row.ok())
        {
            let entry = by_time.entry(row.0).or_default();
            match row.1.as_str() {
                "UDP" => entry.0 += row.2 * 8.0 / 60.0,
                "TCP" => entry.1 += row.2 * 8.0 / 60.0,
                "ICMP" => entry.2 += row.2 * 8.0 / 60.0,
                _ => {}
            }
        }
        Ok(by_time
            .into_iter()
            .map(|(timestamp, (udp_bps, tcp_bps, icmp_bps))| FlowTimeseries {
                timestamp,
                udp_bps,
                tcp_bps,
                icmp_bps,
            })
            .collect())
    }

    pub fn save_alert(&self, alert: &AlertEvent) -> Result<i64, AppError> {
        self.connection.execute(
            "INSERT INTO alert_events (device_id, alert_type, severity, details, created_at)
             VALUES (?1, ?2, ?3, ?4, CURRENT_TIMESTAMP)",
            params![
                alert.device_id,
                alert.alert_type,
                alert.severity,
                alert.details
            ],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    pub fn cleanup_old_history(&self, history_days: u32) -> Result<usize, AppError> {
        let days = history_days.max(1).to_string();
        let mut deleted = self.connection.execute(
            "DELETE FROM alert_events WHERE datetime(created_at) < datetime('now', '-' || ?1 || ' days')",
            params![days],
        )?;

        deleted += self.connection.execute(
            "DELETE FROM device_metrics WHERE datetime(sampled_at) < datetime('now', '-' || ?1 || ' days')",
            params![days],
        )?;
        deleted += self.connection.execute(
            "DELETE FROM interface_samples WHERE datetime(sampled_at) < datetime('now', '-' || ?1 || ' days')",
            params![days],
        )?;
        deleted += self.connection.execute(
            "DELETE FROM template_metric_samples WHERE datetime(sampled_at) < datetime('now', '-' || ?1 || ' days')",
            params![days],
        )?;
        deleted += self.connection.execute(
            "DELETE FROM flow_records WHERE datetime(observed_at) < datetime('now', '-5 minutes')",
            [],
        )?;
        deleted += self.connection.execute(
            "DELETE FROM aggregated_flows_1m WHERE datetime(bucket_start) < datetime('now', '-24 hours')",
            [],
        )?;
        deleted += self.connection.execute(
            "DELETE FROM aggregated_conversations_1m_v2 WHERE datetime(bucket_start) < datetime('now', '-24 hours')",
            [],
        )?;
        self.enforce_flow_database_limit()?;

        Ok(deleted)
    }

    fn enforce_flow_database_limit(&self) -> Result<(), AppError> {
        const MAX_DATABASE_BYTES: i64 = 2 * 1024 * 1024 * 1024;
        let page_size: i64 = self
            .connection
            .query_row("PRAGMA page_size", [], |row| row.get(0))?;
        let page_count: i64 = self
            .connection
            .query_row("PRAGMA page_count", [], |row| row.get(0))?;
        if page_size.saturating_mul(page_count) <= MAX_DATABASE_BYTES {
            return Ok(());
        }

        self.connection.execute(
            "DELETE FROM aggregated_flows_1m WHERE bucket_start IN (SELECT bucket_start FROM aggregated_flows_1m ORDER BY datetime(bucket_start) ASC LIMIT 1440)",
            [],
        )?;
        self.connection.execute(
            "DELETE FROM aggregated_conversations_1m_v2 WHERE rowid IN (SELECT rowid FROM aggregated_conversations_1m_v2 ORDER BY datetime(bucket_start) ASC LIMIT 10000)",
            [],
        )?;
        self.connection.execute(
            "DELETE FROM flow_records WHERE id IN (SELECT id FROM flow_records ORDER BY datetime(observed_at) ASC LIMIT 10000)",
            [],
        )?;
        self.connection.execute_batch("PRAGMA incremental_vacuum")?;
        Ok(())
    }

    /// デバイスの各インターフェースについて、直近2サンプルの差分からスパイクを抽出する。
    pub fn check_interface_spikes(
        &self,
        device_id: i64,
        spike_threshold: u64,
    ) -> Result<Vec<InterfaceSpike>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT if_index, if_name, link_status,
                    in_errors, out_errors, in_discards, out_discards, late_collisions,
                    sampled_at
             FROM interface_samples
             WHERE device_id = ?1
             ORDER BY if_index ASC, sampled_at DESC, id DESC",
        )?;

        let mut by_if: std::collections::HashMap<i32, Vec<InterfaceSample>> =
            std::collections::HashMap::new();
        let rows = stmt.query_map(params![device_id], |row| {
            Ok(InterfaceSample {
                id: None,
                device_id,
                if_index: row.get(0)?,
                if_name: row.get(1)?,
                link_status: row.get(2)?,
                in_errors: row.get::<_, i64>(3)? as u64,
                out_errors: row.get::<_, i64>(4)? as u64,
                in_packets: 0,
                out_packets: 0,
                in_discards: row.get::<_, i64>(5)? as u64,
                out_discards: row.get::<_, i64>(6)? as u64,
                late_collisions: row.get::<_, i64>(7)? as u64,
                fcs_errors: 0,
                alignment_errors: 0,
                frame_too_longs: 0,
                internal_mac_receive_errors: 0,
                rx_optical_power_dbm: None,
                tx_power_dbm: None,
                in_octets: 0,
                out_octets: 0,
                bandwidth_utilization: 0.0,
                sampled_at: row.get(8)?,
            })
        })?;

        for item in rows.filter_map(|r| r.ok()) {
            let entry = by_if.entry(item.if_index).or_default();
            if entry.len() < 2 {
                entry.push(item);
            }
        }

        let mut spikes = Vec::new();
        for (_if_index, samples) in by_if {
            if samples.len() < 2 {
                continue;
            }
            let latest = &samples[0];
            let previous = &samples[1];
            let in_errors_delta = counter32_delta(previous.in_errors, latest.in_errors);
            let out_errors_delta = counter32_delta(previous.out_errors, latest.out_errors);
            let in_discards_delta = counter32_delta(previous.in_discards, latest.in_discards);
            let out_discards_delta = counter32_delta(previous.out_discards, latest.out_discards);
            let late_collisions_delta =
                counter32_delta(previous.late_collisions, latest.late_collisions);
            let total_delta =
                in_errors_delta + out_errors_delta + in_discards_delta + out_discards_delta;
            if total_delta < spike_threshold {
                continue;
            }

            spikes.push(InterfaceSpike {
                if_index: latest.if_index,
                if_name: latest.if_name.clone(),
                link_status: latest.link_status.clone(),
                in_errors_delta,
                out_errors_delta,
                in_discards_delta,
                out_discards_delta,
                late_collisions_delta,
                total_delta,
                latest_sampled_at: latest.sampled_at.clone(),
                previous_sampled_at: previous.sampled_at.clone(),
            });
        }

        spikes.sort_by(|a, b| {
            b.total_delta
                .cmp(&a.total_delta)
                .then(a.if_index.cmp(&b.if_index))
        });
        Ok(spikes)
    }

    /// 直近サンプル時刻を返す（ポーリング重複防止用）
    pub fn latest_sample_time(&self, device_id: i64) -> Result<Option<String>, AppError> {
        match self.connection.query_row(
            "SELECT sampled_at FROM interface_samples WHERE device_id = ?1 ORDER BY sampled_at DESC LIMIT 1",
            params![device_id],
            |row| row.get::<_, String>(0),
        ) {
            Ok(t) => Ok(Some(t)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    // ─── Device Metrics ───────────────────────────────────────────────────

    pub fn save_device_metrics(&self, metrics: &DeviceMetrics) -> Result<(), AppError> {
        self.connection.execute(
            "INSERT INTO device_metrics (device_id, cpu_usage, memory_usage, memory_used_bytes, sampled_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                metrics.device_id,
                metrics.cpu_usage.map(|v| v as i64),
                metrics.memory_usage.map(|v| v as i64),
                metrics.memory_used_bytes.map(|v| v as i64),
                metrics.sampled_at
            ],
        )?;
        Ok(())
    }

    pub fn save_template_metric_samples(
        &self,
        device_id: i64,
        metrics: &[crate::snmp::client::TemplateMetricReading],
        sampled_at: &str,
    ) -> Result<usize, AppError> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut saved = 0;
        for metric in metrics {
            let Some(value) = metric.value_text.as_deref() else {
                continue;
            };
            let data_type = match metric.data_type {
                crate::snmp::template::NumericDataType::Gauge => "gauge",
                crate::snmp::template::NumericDataType::Counter => "counter",
            };
            transaction.execute(
                "INSERT INTO template_metric_samples(device_id, metric_key, label, unit, data_type, value, sampled_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![device_id, metric.key, metric.label, metric.unit, data_type, value, sampled_at],
            )?;
            saved += 1;
        }
        transaction.commit()?;
        Ok(saved)
    }

    pub fn get_template_metric_history(
        &self,
        device_id: i64,
        metric_key: &str,
        limit: usize,
    ) -> Result<Vec<crate::db::models::TemplateMetricSample>, AppError> {
        let mut statement = self.connection.prepare(
            "SELECT id, device_id, metric_key, label, unit, data_type, value, sampled_at
             FROM template_metric_samples
             WHERE device_id = ?1 AND metric_key = ?2
             ORDER BY sampled_at DESC, id DESC LIMIT ?3",
        )?;
        let mut samples = statement
            .query_map(params![device_id, metric_key, limit as i64], |row| {
                Ok(crate::db::models::TemplateMetricSample {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    metric_key: row.get(2)?,
                    label: row.get(3)?,
                    unit: row.get(4)?,
                    data_type: row.get(5)?,
                    value: row.get(6)?,
                    sampled_at: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        samples.reverse();
        Ok(samples)
    }

    pub fn get_monitoring_history(
        &self,
        device_id: i64,
        start: &str,
        end: &str,
    ) -> Result<serde_json::Value, AppError> {
        let mut statement = self.connection.prepare(
            "WITH ranked AS (
                SELECT if_index, sampled_at, in_errors, out_errors, in_discards, out_discards,
                       bandwidth_utilization,
                       ROW_NUMBER() OVER (PARTITION BY if_index ORDER BY julianday(sampled_at), id) AS position,
                       COUNT(*) OVER (PARTITION BY if_index) AS total
                FROM interface_samples
                WHERE device_id = ?1
                  AND sampled_at >= date(?2, '-1 day') AND sampled_at < date(?3, '+2 days')
                  AND julianday(sampled_at) BETWEEN julianday(?2) AND julianday(?3)
             )
             SELECT if_index, sampled_at, in_errors, out_errors, in_discards, out_discards,
                    bandwidth_utilization
             FROM ranked
             WHERE (position - 1) % MAX(1, (total + 597) / 599) = 0 OR position = total
             ORDER BY if_index, julianday(sampled_at)",
        )?;
        let rows = statement.query_map(params![device_id, start, end], |row| {
            Ok((
                row.get::<_, i32>(0)?,
                serde_json::json!({
                    "t": row.get::<_, String>(1)?,
                    "in_err": row.get::<_, i64>(2)?, "out_err": row.get::<_, i64>(3)?,
                    "in_dis": row.get::<_, i64>(4)?, "out_dis": row.get::<_, i64>(5)?,
                    "bw": row.get::<_, f64>(6)?,
                }),
            ))
        })?;
        let mut interfaces: std::collections::BTreeMap<i32, Vec<serde_json::Value>> =
            std::collections::BTreeMap::new();
        for row in rows {
            let (index, point) = row?;
            interfaces.entry(index).or_default().push(point);
        }
        let mut statement = self.connection.prepare(
            "WITH ranked AS (
                SELECT sampled_at, cpu_usage, memory_usage, memory_used_bytes,
                       ROW_NUMBER() OVER (ORDER BY julianday(sampled_at), id) AS position,
                       COUNT(*) OVER () AS total
                FROM device_metrics
                WHERE device_id = ?1
                  AND sampled_at >= date(?2, '-1 day') AND sampled_at < date(?3, '+2 days')
                  AND julianday(sampled_at) BETWEEN julianday(?2) AND julianday(?3)
             )
             SELECT sampled_at, cpu_usage, memory_usage, memory_used_bytes
             FROM ranked
             WHERE (position - 1) % MAX(1, (total + 597) / 599) = 0 OR position = total
             ORDER BY julianday(sampled_at)",
        )?;
        let metrics = statement.query_map(params![device_id, start, end], |row| {
            Ok(serde_json::json!({
                "t": row.get::<_, String>(0)?,
                "cpu": row.get::<_, Option<i64>>(1)?.filter(|value| (0..=100).contains(value)),
                "memory": row.get::<_, Option<i64>>(2)?.filter(|value| (0..=100).contains(value)),
                "memory_bytes": row.get::<_, Option<i64>>(3)?,
            }))
        })?.collect::<Result<Vec<_>, _>>()?;
        Ok(serde_json::json!({
            "if_series": interfaces.into_iter().map(|(index, points)| serde_json::json!({"if_index": index, "points": points})).collect::<Vec<_>>(),
            "metrics": metrics,
            "max_points_per_series": 600,
        }))
    }

    /// 直近 `limit` 件の CPU/メモリ履歴を時系列昇順で返す
    pub fn get_device_metrics_history(
        &self,
        device_id: i64,
        limit: usize,
    ) -> Result<Vec<DeviceMetrics>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, device_id, cpu_usage, memory_usage, memory_used_bytes, sampled_at
             FROM device_metrics
             WHERE device_id = ?1
             ORDER BY sampled_at DESC
             LIMIT ?2",
        )?;
        let rows: Vec<DeviceMetrics> = stmt
            .query_map(params![device_id, limit as i64], |row| {
                Ok(DeviceMetrics {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    cpu_usage: row.get::<_, Option<i64>>(2)?.map(|v| v as u32),
                    memory_usage: row.get::<_, Option<i64>>(3)?.map(|v| v as u32),
                    memory_used_bytes: row.get::<_, Option<i64>>(4)?.map(|v| v as u64),
                    sampled_at: row.get(5)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        // DESC で取得 → 昇順に反転して返す
        let mut asc = rows;
        asc.reverse();
        Ok(asc)
    }

    // ─── Interface History ────────────────────────────────────────────────

    /// インターフェース別の直近サンプル履歴（各 if_index ごとに最新 limit 件）
    pub fn get_interface_history(
        &self,
        device_id: i64,
        limit: usize,
    ) -> Result<Vec<InterfaceSample>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, device_id, if_index, if_name, link_status,
                    in_errors, out_errors, in_packets, out_packets, in_discards, out_discards, late_collisions,
                    fcs_errors, alignment_errors, frame_too_longs, internal_mac_receive_errors, rx_optical_power_dbm,
                    in_octets, out_octets,
                    bandwidth_utilization, sampled_at, tx_power_dbm
             FROM interface_samples
             WHERE device_id = ?1
             ORDER BY sampled_at DESC
             LIMIT ?2",
        )?;
        let mut rows: Vec<InterfaceSample> = stmt
            .query_map(params![device_id, limit as i64], |row| {
                Ok(InterfaceSample {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    if_index: row.get(2)?,
                    if_name: row.get(3)?,
                    link_status: row.get(4)?,
                    in_errors: row.get::<_, i64>(5)? as u64,
                    out_errors: row.get::<_, i64>(6)? as u64,
                    in_packets: row.get::<_, i64>(7)? as u64,
                    out_packets: row.get::<_, i64>(8)? as u64,
                    in_discards: row.get::<_, i64>(9)? as u64,
                    out_discards: row.get::<_, i64>(10)? as u64,
                    late_collisions: row.get::<_, i64>(11)? as u64,
                    fcs_errors: row.get::<_, i64>(12)? as u64,
                    alignment_errors: row.get::<_, i64>(13)? as u64,
                    frame_too_longs: row.get::<_, i64>(14)? as u64,
                    internal_mac_receive_errors: row.get::<_, i64>(15)? as u64,
                    rx_optical_power_dbm: row.get(16)?,
                    tx_power_dbm: row.get(21)?,
                    in_octets: row.get::<_, i64>(17)? as u64,
                    out_octets: row.get::<_, i64>(18)? as u64,
                    bandwidth_utilization: row.get(19)?,
                    sampled_at: row.get(20)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        rows.reverse();
        Ok(rows)
    }

    /// 最新インターフェーススナップショット（if_index ごとに最新1件）
    pub fn get_latest_interfaces(&self, device_id: i64) -> Result<Vec<InterfaceSample>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, device_id, if_index, if_name, link_status,
                    in_errors, out_errors, in_packets, out_packets, in_discards, out_discards, late_collisions,
                    fcs_errors, alignment_errors, frame_too_longs, internal_mac_receive_errors, rx_optical_power_dbm,
                    in_octets, out_octets,
                    bandwidth_utilization, sampled_at, tx_power_dbm
             FROM interface_samples
             WHERE (device_id, if_index, sampled_at) IN (
                 SELECT device_id, if_index, MAX(sampled_at)
                 FROM interface_samples
                 WHERE device_id = ?1
                 GROUP BY if_index
             )
             ORDER BY if_index",
        )?;
        let rows: Vec<InterfaceSample> = stmt
            .query_map(params![device_id], |row| {
                Ok(InterfaceSample {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    if_index: row.get(2)?,
                    if_name: row.get(3)?,
                    link_status: row.get(4)?,
                    in_errors: row.get::<_, i64>(5)? as u64,
                    out_errors: row.get::<_, i64>(6)? as u64,
                    in_packets: row.get::<_, i64>(7)? as u64,
                    out_packets: row.get::<_, i64>(8)? as u64,
                    in_discards: row.get::<_, i64>(9)? as u64,
                    out_discards: row.get::<_, i64>(10)? as u64,
                    late_collisions: row.get::<_, i64>(11)? as u64,
                    fcs_errors: row.get::<_, i64>(12)? as u64,
                    alignment_errors: row.get::<_, i64>(13)? as u64,
                    frame_too_longs: row.get::<_, i64>(14)? as u64,
                    internal_mac_receive_errors: row.get::<_, i64>(15)? as u64,
                    rx_optical_power_dbm: row.get(16)?,
                    tx_power_dbm: row.get(21)?,
                    in_octets: row.get::<_, i64>(17)? as u64,
                    out_octets: row.get::<_, i64>(18)? as u64,
                    bandwidth_utilization: row.get(19)?,
                    sampled_at: row.get(20)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }

    pub fn get_latest_interface_sample(
        &self,
        device_id: i64,
        if_index: i32,
    ) -> Result<Option<InterfaceSample>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, device_id, if_index, if_name, link_status,
                    in_errors, out_errors, in_packets, out_packets, in_discards, out_discards, late_collisions,
                    fcs_errors, alignment_errors, frame_too_longs, internal_mac_receive_errors, rx_optical_power_dbm,
                    in_octets, out_octets, bandwidth_utilization, sampled_at, tx_power_dbm
             FROM interface_samples
             WHERE device_id = ?1 AND if_index = ?2
             ORDER BY sampled_at DESC, id DESC
             LIMIT 1",
        )?;

        match stmt.query_row(params![device_id, if_index], |row| {
            Ok(InterfaceSample {
                id: row.get(0)?,
                device_id: row.get(1)?,
                if_index: row.get(2)?,
                if_name: row.get(3)?,
                link_status: row.get(4)?,
                in_errors: row.get::<_, i64>(5)? as u64,
                out_errors: row.get::<_, i64>(6)? as u64,
                in_packets: row.get::<_, i64>(7)? as u64,
                out_packets: row.get::<_, i64>(8)? as u64,
                in_discards: row.get::<_, i64>(9)? as u64,
                out_discards: row.get::<_, i64>(10)? as u64,
                late_collisions: row.get::<_, i64>(11)? as u64,
                fcs_errors: row.get::<_, i64>(12)? as u64,
                alignment_errors: row.get::<_, i64>(13)? as u64,
                frame_too_longs: row.get::<_, i64>(14)? as u64,
                internal_mac_receive_errors: row.get::<_, i64>(15)? as u64,
                rx_optical_power_dbm: row.get(16)?,
                tx_power_dbm: row.get(21)?,
                in_octets: row.get::<_, i64>(17)? as u64,
                out_octets: row.get::<_, i64>(18)? as u64,
                bandwidth_utilization: row.get(19)?,
                sampled_at: row.get(20)?,
            })
        }) {
            Ok(sample) => Ok(Some(sample)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// 指定インターフェースの直近サンプルを新しい順で返す。
    pub fn get_recent_interface_samples(
        &self,
        device_id: i64,
        if_index: i32,
        limit: usize,
    ) -> Result<Vec<InterfaceSample>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, device_id, if_index, if_name, link_status,
                    in_errors, out_errors, in_packets, out_packets, in_discards, out_discards, late_collisions,
                    fcs_errors, alignment_errors, frame_too_longs, internal_mac_receive_errors, rx_optical_power_dbm,
                    in_octets, out_octets, bandwidth_utilization, sampled_at, tx_power_dbm
             FROM interface_samples
             WHERE device_id = ?1 AND if_index = ?2
             ORDER BY sampled_at DESC, id DESC
             LIMIT ?3",
        )?;

        let rows: Vec<InterfaceSample> = stmt
            .query_map(params![device_id, if_index, limit as i64], |row| {
                Ok(InterfaceSample {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    if_index: row.get(2)?,
                    if_name: row.get(3)?,
                    link_status: row.get(4)?,
                    in_errors: row.get::<_, i64>(5)? as u64,
                    out_errors: row.get::<_, i64>(6)? as u64,
                    in_packets: row.get::<_, i64>(7)? as u64,
                    out_packets: row.get::<_, i64>(8)? as u64,
                    in_discards: row.get::<_, i64>(9)? as u64,
                    out_discards: row.get::<_, i64>(10)? as u64,
                    late_collisions: row.get::<_, i64>(11)? as u64,
                    fcs_errors: row.get::<_, i64>(12)? as u64,
                    alignment_errors: row.get::<_, i64>(13)? as u64,
                    frame_too_longs: row.get::<_, i64>(14)? as u64,
                    internal_mac_receive_errors: row.get::<_, i64>(15)? as u64,
                    rx_optical_power_dbm: row.get(16)?,
                    tx_power_dbm: row.get(21)?,
                    in_octets: row.get::<_, i64>(17)? as u64,
                    out_octets: row.get::<_, i64>(18)? as u64,
                    bandwidth_utilization: row.get(19)?,
                    sampled_at: row.get(20)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();

        Ok(rows)
    }

    // ─── Alert History ────────────────────────────────────────────────────

    pub fn get_alert_history(
        &self,
        device_id: i64,
        limit: usize,
    ) -> Result<Vec<AlertEvent>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, device_id, alert_type, severity, details, created_at
             FROM alert_events
             WHERE device_id = ?1
             ORDER BY datetime(created_at) DESC, id DESC
             LIMIT ?2",
        )?;
        let rows: Vec<AlertEvent> = stmt
            .query_map(params![device_id, limit as i64], |row| {
                Ok(AlertEvent {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    alert_type: row.get(2)?,
                    severity: row.get(3)?,
                    details: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }

    pub fn get_recent_alerts(&self, limit: usize) -> Result<Vec<RecentAlert>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT a.id, a.device_id, COALESCE(NULLIF(d.display_name, ''), NULLIF(d.name, ''), d.ip), d.ip, a.alert_type, a.severity, a.details, a.created_at
             FROM alert_events a
             JOIN devices d ON d.id = a.device_id
             ORDER BY a.created_at DESC, a.id DESC
             LIMIT ?1",
        )?;

        let rows: Vec<RecentAlert> = stmt
            .query_map(params![limit as i64], |row| {
                Ok(RecentAlert {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    device_name: row.get(2)?,
                    device_ip: row.get(3)?,
                    alert_type: row.get(4)?,
                    severity: row.get(5)?,
                    details: row.get(6)?,
                    created_at: row.get(7)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();

        Ok(rows)
    }

    pub fn get_alert_history_page(
        &self,
        filter: &AlertHistoryFilter,
        limit: usize,
        offset: usize,
    ) -> Result<AlertHistoryPage, AppError> {
        let (where_clause, values) = alert_filter_clause(filter, true);
        let count_sql = format!(
            "SELECT COUNT(*) FROM alert_events a
             LEFT JOIN devices d ON d.id = a.device_id
             WHERE {where_clause}"
        );
        let total: i64 =
            self.connection
                .query_row(&count_sql, params_from_iter(values.iter()), |row| {
                    row.get(0)
                })?;

        let (unacknowledged_where, unacknowledged_values) = alert_filter_clause(filter, false);
        let unacknowledged_sql = format!(
            "SELECT COUNT(*) FROM alert_events a
             LEFT JOIN devices d ON d.id = a.device_id
             WHERE a.acknowledged_at IS NULL AND {unacknowledged_where}"
        );
        let unacknowledged_count: i64 = self.connection.query_row(
            &unacknowledged_sql,
            params_from_iter(unacknowledged_values.iter()),
            |row| row.get(0),
        )?;

        let list_sql = format!(
            "SELECT a.id, a.device_id,
                    COALESCE(NULLIF(d.display_name, ''), NULLIF(d.name, ''), d.ip, CAST(a.device_id AS TEXT)),
                    COALESCE(d.ip, ''), a.alert_type, a.severity, a.details, a.created_at, a.acknowledged_at
             FROM alert_events a
             LEFT JOIN devices d ON d.id = a.device_id
             WHERE {where_clause}
             ORDER BY datetime(a.created_at) DESC, a.id DESC
             LIMIT ? OFFSET ?"
        );
        let mut list_values = values;
        list_values.push(Value::Integer(limit as i64));
        list_values.push(Value::Integer(offset as i64));
        let mut statement = self.connection.prepare(&list_sql)?;
        let items = statement
            .query_map(params_from_iter(list_values.iter()), |row| {
                Ok(AlertHistoryItem {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    device_name: row.get(2)?,
                    device_ip: row.get(3)?,
                    alert_type: row.get(4)?,
                    severity: row.get(5)?,
                    details: row.get(6)?,
                    created_at: row.get(7)?,
                    acknowledged_at: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(AlertHistoryPage {
            total: total as usize,
            unacknowledged_count: unacknowledged_count as usize,
            items,
        })
    }

    pub fn count_unacknowledged_alerts(&self) -> Result<usize, AppError> {
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM alert_events WHERE acknowledged_at IS NULL",
            [],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    pub fn acknowledge_alert(
        &self,
        id: i64,
        acknowledged_at: &str,
    ) -> Result<Option<String>, AppError> {
        self.connection.execute(
            "UPDATE alert_events
             SET acknowledged_at = COALESCE(acknowledged_at, ?1)
             WHERE id = ?2",
            params![acknowledged_at, id],
        )?;
        Ok(self
            .connection
            .query_row(
                "SELECT acknowledged_at FROM alert_events WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn acknowledge_matching_alerts(
        &self,
        filter: &AlertHistoryFilter,
        acknowledged_at: &str,
    ) -> Result<usize, AppError> {
        let (where_clause, mut values) = alert_filter_clause(filter, false);
        let sql = format!(
            "UPDATE alert_events
             SET acknowledged_at = ?1
             WHERE acknowledged_at IS NULL
               AND id IN (
                   SELECT a.id FROM alert_events a
                   LEFT JOIN devices d ON d.id = a.device_id
                   WHERE {where_clause}
               )"
        );
        values.insert(0, Value::Text(acknowledged_at.to_string()));
        Ok(self
            .connection
            .execute(&sql, params_from_iter(values.iter()))?)
    }

    pub fn clear_alert_history(&self, acknowledged_only: bool) -> Result<usize, AppError> {
        let sql = if acknowledged_only {
            "DELETE FROM alert_events WHERE acknowledged_at IS NOT NULL"
        } else {
            "DELETE FROM alert_events"
        };
        Ok(self.connection.execute(sql, [])?)
    }

    /// 保存済みの interface_error_spike アラートから直近10分のスパイク一覧を返す。
    pub fn get_recent_interface_spikes(
        &self,
        device_id: i64,
        limit: usize,
    ) -> Result<Vec<InterfaceSpike>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT id, device_id, alert_type, severity, details, created_at
             FROM alert_events
             WHERE device_id = ?1
               AND alert_type = 'interface_error_spike'
               AND datetime(created_at) >= datetime('now', '-10 minutes')
             ORDER BY datetime(created_at) DESC, id DESC
             LIMIT ?2",
        )?;
        let alerts: Vec<AlertEvent> = stmt
            .query_map(params![device_id, limit as i64], |row| {
                Ok(AlertEvent {
                    id: row.get(0)?,
                    device_id: row.get(1)?,
                    alert_type: row.get(2)?,
                    severity: row.get(3)?,
                    details: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        let mut spikes = Vec::new();

        for alert in alerts {
            let Some((
                if_name,
                if_index,
                total_delta,
                in_errors_delta,
                out_errors_delta,
                in_discards_delta,
                out_discards_delta,
            )) = parse_interface_spike_details(&alert.details)
            else {
                continue;
            };

            let link_status = self
                .get_latest_interface_sample(device_id, if_index)
                .ok()
                .flatten()
                .map(|s| s.link_status)
                .unwrap_or_else(|| "unknown".to_string());

            spikes.push(InterfaceSpike {
                if_index,
                if_name,
                link_status,
                in_errors_delta,
                out_errors_delta,
                in_discards_delta,
                out_discards_delta,
                late_collisions_delta: 0,
                total_delta,
                latest_sampled_at: alert.created_at.unwrap_or_default(),
                previous_sampled_at: String::new(),
            });
        }

        spikes.sort_by(|a, b| {
            b.latest_sampled_at
                .cmp(&a.latest_sampled_at)
                .then(b.total_delta.cmp(&a.total_delta))
        });
        Ok(spikes)
    }

    /// 各インターフェースの直近2サンプルからカウンタ差分を算出する（3パターン障害検知の入力値）。
    pub fn get_interface_port_deltas(
        &self,
        device_id: i64,
    ) -> Result<HashMap<i32, InterfacePortDelta>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT if_index, in_errors, out_errors, in_discards, out_discards, late_collisions,
                    fcs_errors, alignment_errors, frame_too_longs, internal_mac_receive_errors
             FROM interface_samples
             WHERE device_id = ?1
             ORDER BY if_index ASC, sampled_at DESC, id DESC",
        )?;

        struct Counters {
            in_errors: u64,
            out_errors: u64,
            in_discards: u64,
            out_discards: u64,
            late_collisions: u64,
            fcs_errors: u64,
            alignment_errors: u64,
            frame_too_longs: u64,
            internal_mac_receive_errors: u64,
        }

        let mut by_if: HashMap<i32, Vec<Counters>> = HashMap::new();
        let rows = stmt.query_map(params![device_id], |row| {
            Ok((
                row.get::<_, i32>(0)?,
                Counters {
                    in_errors: row.get::<_, i64>(1)? as u64,
                    out_errors: row.get::<_, i64>(2)? as u64,
                    in_discards: row.get::<_, i64>(3)? as u64,
                    out_discards: row.get::<_, i64>(4)? as u64,
                    late_collisions: row.get::<_, i64>(5)? as u64,
                    fcs_errors: row.get::<_, i64>(6)? as u64,
                    alignment_errors: row.get::<_, i64>(7)? as u64,
                    frame_too_longs: row.get::<_, i64>(8)? as u64,
                    internal_mac_receive_errors: row.get::<_, i64>(9)? as u64,
                },
            ))
        })?;

        for (if_index, counters) in rows.filter_map(|r| r.ok()) {
            let entry = by_if.entry(if_index).or_default();
            if entry.len() < 2 {
                entry.push(counters);
            }
        }

        let mut deltas = HashMap::new();
        for (if_index, samples) in by_if {
            let delta = if samples.len() < 2 {
                InterfacePortDelta::default()
            } else {
                let latest = &samples[0];
                let previous = &samples[1];
                InterfacePortDelta {
                    in_errors_delta: counter32_delta(previous.in_errors, latest.in_errors),
                    out_errors_delta: counter32_delta(previous.out_errors, latest.out_errors),
                    in_discards_delta: counter32_delta(previous.in_discards, latest.in_discards),
                    out_discards_delta: counter32_delta(previous.out_discards, latest.out_discards),
                    late_collisions_delta: counter32_delta(
                        previous.late_collisions,
                        latest.late_collisions,
                    ),
                    fcs_errors_delta: counter32_delta(previous.fcs_errors, latest.fcs_errors),
                    alignment_errors_delta: counter32_delta(
                        previous.alignment_errors,
                        latest.alignment_errors,
                    ),
                    frame_too_longs_delta: counter32_delta(
                        previous.frame_too_longs,
                        latest.frame_too_longs,
                    ),
                    internal_mac_receive_errors_delta: counter32_delta(
                        previous.internal_mac_receive_errors,
                        latest.internal_mac_receive_errors,
                    ),
                }
            };
            deltas.insert(if_index, delta);
        }

        Ok(deltas)
    }
}

fn application_name(protocol: String, destination_port: u16) -> String {
    let custom_name = crate::exe_dir().join("config").join("services.toml");
    if let Ok(content) = std::fs::read_to_string(custom_name)
        && let Ok(value) = content.parse::<toml::Value>()
        && let Some(name) = value
            .get("services")
            .and_then(|services| services.get(destination_port.to_string()))
            .and_then(toml::Value::as_str)
    {
        return format!("{name} ({protocol}/{destination_port})");
    }
    let name = match destination_port {
        22 => "SSH",
        53 => "DNS",
        80 => "HTTP",
        123 => "NTP",
        161 => "SNMP",
        443 => "HTTPS",
        3306 => "MySQL",
        5432 => "PostgreSQL",
        8080 => "HTTP-Alt",
        _ => return format!("{protocol}/{destination_port}"),
    };
    format!("{name} ({protocol}/{destination_port})")
}

/// SNMP Counter32 のラップとカウンタリセットを区別して差分を算出する。
///
/// 現在値が小さくなっただけではラップとは限らない。機器再起動や
/// インターフェース再初期化でもカウンタは小さくなるため、前回値が
/// ラップ直前の領域にある場合だけ wrap-around として扱う。
pub(crate) fn counter32_delta(previous: u64, current: u64) -> u64 {
    if current >= previous {
        current - previous
    } else if previous >= u32::MAX as u64 - 1_000_000 {
        (u32::MAX as u64 + 1 - previous) + current
    } else {
        0
    }
}

fn parse_interface_spike_details(details: &str) -> Option<(String, i32, u64, u64, u64, u64, u64)> {
    let rest = details.strip_prefix("Interface ")?;
    let (if_name, rest) = rest.split_once(" (if-")?;
    let (if_index_str, rest) = rest.split_once(") spiked by ")?;
    let (total_delta_str, rest) = rest.split_once(": in_errors +")?;
    let (in_errors_str, rest) = rest.split_once(", out_errors +")?;
    let (out_errors_str, rest) = rest.split_once(", in_discards +")?;
    let (in_discards_str, rest) = rest.split_once(", out_discards +")?;
    let (out_discards_str, _) = rest.split_once(" (threshold: ")?;

    Some((
        if_name.to_string(),
        if_index_str.parse().ok()?,
        total_delta_str.parse().ok()?,
        in_errors_str.parse().ok()?,
        out_errors_str.parse().ok()?,
        in_discards_str.parse().ok()?,
        out_discards_str.parse().ok()?,
    ))
}

#[cfg(test)]
mod counter_tests {
    use super::counter32_delta;

    #[test]
    fn poll_diagnostic_keeps_only_latest_classification_and_clears_on_success() {
        use super::Repository;
        use crate::db::sqlite::initialize_database;
        use crate::snmp::client::PollFailureKind;
        let repository =
            Repository::new(initialize_database(std::path::Path::new(":memory:")).unwrap())
                .unwrap();
        let id = repository
            .save_device_config(&crate::device::DeviceConfig::new("192.0.2.1", "secret"))
            .unwrap();
        repository
            .record_poll_diagnostic(id, Some(PollFailureKind::Timeout))
            .unwrap();
        repository
            .record_poll_diagnostic(id, Some(PollFailureKind::Unreachable))
            .unwrap();
        let stored: String = repository
            .connection
            .query_row(
                "SELECT error_kind FROM device_poll_diagnostics WHERE device_id=?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, "unreachable");
        repository.record_poll_diagnostic(id, None).unwrap();
        let cleared: Option<String> = repository
            .connection
            .query_row(
                "SELECT error_kind FROM device_poll_diagnostics WHERE device_id=?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cleared, None);
        repository.remove_device_by_ip("192.0.2.1").unwrap();
        let count: u64 = repository
            .connection
            .query_row("SELECT COUNT(*) FROM device_poll_diagnostics", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn counter_reset_does_not_become_a_near_u32_max_delta() {
        assert_eq!(counter32_delta(2_000, 22), 0);
    }

    #[test]
    fn counter32_wrap_is_preserved_near_the_upper_boundary() {
        let previous = u32::MAX as u64 - 10;
        assert_eq!(counter32_delta(previous, 25), 36);
    }

    #[test]
    fn high_frequency_metrics_never_invoke_encrypt_or_decrypt() {
        use super::*;
        use crate::{
            crypto::CRYPTO_OPERATIONS, db::sqlite::initialize_database, device::DeviceConfig,
        };
        let repository =
            Repository::new(initialize_database(std::path::Path::new(":memory:")).unwrap())
                .unwrap();
        let id = repository
            .save_device_config(&DeviceConfig::new("192.0.2.1", "private"))
            .unwrap();
        let operations = CRYPTO_OPERATIONS.with(|count| count.get());
        let metrics = DeviceMetrics {
            id: None,
            device_id: id,
            cpu_usage: Some(42),
            memory_usage: Some(53),
            memory_used_bytes: Some(1024),
            sampled_at: "2026-10-24 00:00:00".into(),
        };
        let mut interface =
            crate::monitor::interface::InterfaceMonitor::new(1, "xe-0/0/0").into_sample(id);
        interface.rx_optical_power_dbm = Some(-3.5);
        interface.tx_power_dbm = Some(-4.2);
        let transaction = repository.connection.unchecked_transaction().unwrap();
        for _ in 0..1000 {
            repository.save_device_metrics(&metrics).unwrap();
            repository.save_sample(&interface).unwrap();
        }
        transaction.commit().unwrap();
        assert_eq!(CRYPTO_OPERATIONS.with(|count| count.get()), operations);
        let types: (String, String, String) = repository.connection.query_row(
            "SELECT typeof(cpu_usage), typeof(memory_usage), typeof(memory_used_bytes) FROM device_metrics LIMIT 1",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(
            types,
            ("integer".into(), "integer".into(), "integer".into())
        );
        assert_eq!(
            repository
                .get_latest_interface_sample(id, 1)
                .unwrap()
                .unwrap()
                .rx_optical_power_dbm,
            Some(-3.5)
        );
    }

    #[test]
    #[ignore = "manual throughput comparison"]
    fn metric_insert_throughput_matches_unencrypted_sql() {
        use super::*;
        use crate::{db::sqlite::initialize_database, device::DeviceConfig};
        use std::time::Instant;
        let directory = tempfile::tempdir().unwrap();
        let repository =
            Repository::new(initialize_database(&directory.path().join("encrypted.db")).unwrap())
                .unwrap();
        let id = repository
            .save_device_config(&DeviceConfig::new("192.0.2.1", "private"))
            .unwrap();
        let plain = initialize_database(&directory.path().join("plain.db")).unwrap();
        plain.execute("INSERT INTO devices(id,name,ip,community,device_type) VALUES (1,'plain','192.0.2.1','private','switch')", []).unwrap();
        let metrics = DeviceMetrics {
            id: None,
            device_id: id,
            cpu_usage: Some(42),
            memory_usage: Some(53),
            memory_used_bytes: Some(1024),
            sampled_at: "2026-10-24 00:00:00".into(),
        };
        let mut encrypted_times = Vec::new();
        let mut plain_times = Vec::new();
        for pass in 0..6 {
            for encrypted in if pass % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                let connection = if encrypted {
                    &repository.connection
                } else {
                    &plain
                };
                let transaction = connection.unchecked_transaction().unwrap();
                let start = Instant::now();
                for _ in 0..10_000 {
                    if encrypted {
                        repository.save_device_metrics(&metrics).unwrap();
                    } else {
                        plain.execute(
                            "INSERT INTO device_metrics (device_id, cpu_usage, memory_usage, memory_used_bytes, sampled_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![id,42,53,1024,metrics.sampled_at],
                        ).unwrap();
                    }
                }

                transaction.commit().unwrap();
                if encrypted {
                    encrypted_times.push(start.elapsed());
                } else {
                    plain_times.push(start.elapsed());
                }
            }
        }
        encrypted_times.sort();
        plain_times.sort();
        println!(
            "10,000 metric INSERTs median: protected repository {:?}; plain SQL {:?}; ratio {:.3}",
            encrypted_times[3],
            plain_times[3],
            encrypted_times[3].as_secs_f64() / plain_times[3].as_secs_f64()
        );
        assert_eq!(repository.count_rows("device_metrics").unwrap(), 60_000);
    }
}

#[cfg(test)]
mod alert_history_tests {
    use super::*;
    use crate::db::models::AlertAcknowledgementFilter;
    use crate::db::sqlite::initialize_database;
    use std::path::Path;

    fn repository_with_alerts() -> Repository {
        let repository =
            Repository::new(initialize_database(Path::new(":memory:")).unwrap()).unwrap();
        repository
            .connection
            .execute(
                "INSERT INTO devices(id,name,ip,community,device_type,display_name)
                 VALUES(1,'router-one','192.0.2.1','private','switch','Edge Router One')",
                [],
            )
            .unwrap();
        repository
            .connection
            .execute(
                "INSERT INTO alert_events(device_id,alert_type,severity,details,created_at)
                 VALUES(1,'link_down','critical','Gi1 link down',datetime('now','-1 hour'))",
                [],
            )
            .unwrap();
        repository
            .connection
            .execute(
                "INSERT INTO alert_events(device_id,alert_type,severity,details,created_at,acknowledged_at)
                 VALUES(1,'cpu_high','warning','CPU high',datetime('now','-1 day'),datetime('now'))",
                [],
            )
            .unwrap();
        repository
            .connection
            .execute(
                "INSERT INTO alert_events(device_id,alert_type,severity,details,created_at)
                 VALUES(1,'memory_high','info','Memory high',datetime('now','-2 days'))",
                [],
            )
            .unwrap();
        repository
    }

    #[test]
    fn alert_history_filters_counts_and_paginates() {
        let repository = repository_with_alerts();
        let page = repository
            .get_alert_history_page(&AlertHistoryFilter::default(), 2, 0)
            .unwrap();
        assert_eq!(page.total, 3);
        assert_eq!(page.unacknowledged_count, 2);
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].severity, "critical");
        assert_eq!(page.items[0].device_name, "Edge Router One");
        assert!(page.items[0].acknowledged_at.is_none());

        let next_page = repository
            .get_alert_history_page(&AlertHistoryFilter::default(), 2, 2)
            .unwrap();
        assert_eq!(next_page.total, 3);
        assert_eq!(next_page.items.len(), 1);

        let filtered = repository
            .get_alert_history_page(
                &AlertHistoryFilter {
                    severity: Some("warning".into()),
                    status: AlertAcknowledgementFilter::Acknowledged,
                    query: Some("edge router".into()),
                    days: Some(30),
                },
                20,
                0,
            )
            .unwrap();
        assert_eq!(filtered.total, 1);
        assert_eq!(filtered.unacknowledged_count, 0);
        assert_eq!(filtered.items[0].details, "CPU high");
    }

    #[test]
    fn alert_acknowledgement_is_idempotent_and_history_can_be_cleared_by_status() {
        let repository = repository_with_alerts();
        let id: i64 = repository
            .connection
            .query_row(
                "SELECT id FROM alert_events WHERE severity='critical'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let acknowledged_at = "2026-11-21 00:00:00";
        assert_eq!(
            repository
                .acknowledge_alert(id, acknowledged_at)
                .unwrap()
                .as_deref(),
            Some(acknowledged_at)
        );
        assert_eq!(
            repository
                .acknowledge_alert(id, "2026-11-21 00:01:00")
                .unwrap()
                .as_deref(),
            Some(acknowledged_at)
        );
        assert_eq!(
            repository
                .acknowledge_matching_alerts(
                    &AlertHistoryFilter {
                        severity: Some("info".into()),
                        ..AlertHistoryFilter::default()
                    },
                    acknowledged_at,
                )
                .unwrap(),
            1
        );
        assert_eq!(repository.count_unacknowledged_alerts().unwrap(), 0);
        assert_eq!(repository.clear_alert_history(true).unwrap(), 3);
        assert_eq!(repository.clear_alert_history(false).unwrap(), 0);
    }

    #[test]
    fn rfc3339_and_sqlite_timestamps_compare_sort_and_cleanup_consistently() {
        let repository =
            Repository::new(initialize_database(Path::new(":memory:")).unwrap()).unwrap();
        let device = crate::device::DeviceConfig::new("192.0.2.50", "public");
        let device_id = repository.save_device_config(&device).unwrap();

        // Insert a same-day RFC3339 ('T') flow from 2 hours ago and a fresh one from 5 seconds ago.
        let now = chrono::Utc::now();
        let old_rfc3339 = (now - chrono::Duration::minutes(120)).to_rfc3339();
        let fresh_rfc3339 = (now - chrono::Duration::seconds(5)).to_rfc3339();
        repository
            .save_flow_record(&FlowRecord {
                exporter_ip: Some("192.0.2.50".into()),
                source_ip: "10.0.0.1".into(),
                destination_ip: "10.0.0.2".into(),
                source_port: 1000,
                destination_port: 443,
                protocol: "TCP".into(),
                bytes: 9_000,
                packets: 9,
                ingress_if_index: None,
                egress_if_index: None,
                tcp_flags: 0,
                sampling_rate: 1,
                dscp: 0,
                bgp_next_hop: None,
                l7_hostname: None,
                observed_at: old_rfc3339.clone(),
            })
            .unwrap();
        repository
            .save_flow_record(&FlowRecord {
                exporter_ip: Some("192.0.2.50".into()),
                source_ip: "10.0.0.1".into(),
                destination_ip: "10.0.0.3".into(),
                source_port: 1001,
                destination_port: 53,
                protocol: "UDP".into(),
                bytes: 500,
                packets: 5,
                ingress_if_index: None,
                egress_if_index: None,
                tcp_flags: 0,
                sampling_rate: 1,
                dscp: 0,
                bgp_next_hop: None,
                l7_hostname: None,
                observed_at: fresh_rfc3339,
            })
            .unwrap();

        // 60s window must include only the fresh UDP flow, not the 2-hour-old RFC3339 TCP flow.
        let shares = repository.protocol_shares(60).unwrap();
        assert_eq!(shares.len(), 1);
        assert_eq!(shares[0].protocol, "UDP");
        assert_eq!(shares[0].bytes, 500);

        // Mixed 'T' (older) and ' ' (newer) alert timestamps must sort chronologically.
        let older_t = (now - chrono::Duration::minutes(30)).to_rfc3339();
        let newer_space = (now - chrono::Duration::minutes(5))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        repository
            .connection
            .execute(
                "INSERT INTO alert_events(device_id, alert_type, severity, details, created_at)
                 VALUES (?1, 'OLDER_T', 'warning', 'old', ?2)",
                params![device_id, older_t],
            )
            .unwrap();
        repository
            .connection
            .execute(
                "INSERT INTO alert_events(device_id, alert_type, severity, details, created_at)
                 VALUES (?1, 'NEWER_SPACE', 'critical', 'new', ?2)",
                params![device_id, newer_space],
            )
            .unwrap();
        let history = repository.get_alert_history(device_id, 10).unwrap();
        assert_eq!(history[0].alert_type, "NEWER_SPACE");
        assert_eq!(history[1].alert_type, "OLDER_T");

        // Cleanup removes >5min RFC3339 flow_records and expired device_metrics.
        let expired_metric_ts = (now - chrono::Duration::days(40)).to_rfc3339();
        repository
            .save_device_metrics(&DeviceMetrics {
                id: None,
                device_id,
                cpu_usage: Some(15),
                memory_usage: Some(30),
                memory_used_bytes: Some(1024),
                sampled_at: expired_metric_ts,
            })
            .unwrap();
        let deleted = repository.cleanup_old_history(30).unwrap();
        assert!(deleted >= 2);
        let remaining_flows: i64 = repository
            .connection
            .query_row("SELECT COUNT(*) FROM flow_records", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining_flows, 1);
        let remaining_metrics: i64 = repository
            .connection
            .query_row("SELECT COUNT(*) FROM device_metrics", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining_metrics, 0);
    }
}
