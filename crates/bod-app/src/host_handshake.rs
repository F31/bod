//! 宿主本地控制面的最小实现：受保护握手与连接描述（P0 任务 8.1）。
//!
//! 存在的理由：`desktop.close_action` 与 `server.listen = 127.0.0.1:0` 的语义都要求
//! 「实际地址通过受保护握手交给桌面/CLI」，而此前 P0 只有配置字段、没有对端。
//! 本模块提供三件事：
//!
//! 1. `HostServer`：绑定回环地址，把 `协议/地址/pid/实例 ID/握手令牌` 原子写成描述文件
//!    （Unix 下 0600），并按 `ROUTES` 路由表回应控制面端点（含 SSE 基线订阅）。
//! 2. `probe`：客户端读描述文件 → 确认实例存活 → 用令牌换会话密钥。
//! 3. `request_shutdown`：用会话密钥请求停止，供 `close_action=stop_host` 使用。
//!
//! **本模块只做传输**（CR-003）：读请求、过 Host/Origin 关、分发、写响应。
//! 路径匹配与鉴权声明在 `crate::http_router`，加端点只改 `ROUTES` 表，
//! 不需要动 `handle`。
//!
//! 边界（如实记录，不假装是生产安全模型）：
//! - 令牌与会话密钥都只是本机同用户凭据；P0 不做 TLS，`auth_required` 的 TLS 分支未实现。
//! - 描述文件权限只能保证「同用户可读」以外的人不可读；Windows 依赖用户目录 ACL。
//! - 日志只允许出现地址、pid、实例 ID；令牌与会话密钥永不落日志。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::host_api::{
    self, ErrorResponse, HandshakeRequest, HandshakeResponse, HealthResponse, ShutdownResponse,
};
use crate::http_router::{
    Auth, Contract, ContractBody, ContractResponse, EndpointRequest, Method, Outcome, QueryParam,
    Reply, Request, Route, RouteError, token_eq,
};

/// 控制面协议标识：客户端必须原样确认，避免旧版壳连上新版宿主。
pub const PROTOCOL: &str = "bod-host/v1";
/// 描述文件名（位于 `BOD_HOME` 下）。
pub const DESCRIPTOR_FILE: &str = "host.endpoint.json";
/// 显式只读副本拒绝产品写请求（切片 1 任务 1.4）。
pub const PRODUCT_WRITE_DENIED: &str = "BOD_HOST_READ_ONLY";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    /// 描述文件缺失、损坏或协议不符。
    Descriptor(String),
    /// 地址不可达或连接超时。
    Unreachable(String),
    /// 令牌或会话密钥被拒绝。
    Denied,
    /// 响应不符合协议。
    Protocol(String),
    Io(String),
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Descriptor(detail) => write!(f, "连接描述不可用：{detail}"),
            Self::Unreachable(detail) => write!(f, "宿主不可达：{detail}"),
            Self::Denied => write!(f, "握手凭据被拒绝"),
            Self::Protocol(detail) => write!(f, "控制面响应不符合协议：{detail}"),
            Self::Io(detail) => write!(f, "控制面 I/O 失败：{detail}"),
        }
    }
}

impl std::error::Error for HostError {}

/// 宿主写出的连接描述。持有握手令牌，因此此结构体本身不得打印。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostDescriptor {
    pub protocol: String,
    pub address: String,
    pub pid: u32,
    pub instance_id: String,
    pub handshake_token: String,
    pub written_at_ms: i64,
}

impl HostDescriptor {
    /// 可安全写日志的一段事实：不含令牌。
    pub fn public_summary(&self) -> String {
        format!(
            "{} address={} pid={} instance={}",
            self.protocol, self.address, self.pid, self.instance_id
        )
    }
}

/// 握手成功后的连接句柄：会话密钥只在内存里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedHost {
    pub descriptor: HostDescriptor,
    pub session_key: String,
}

/// P0 的宿主目录：`BOD_HOME` 优先，否则用户主目录下的 `.bod`。
pub fn default_home() -> PathBuf {
    if let Some(home) = std::env::var_os("BOD_HOME") {
        return PathBuf::from(home);
    }
    let base = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(".bod")
}

/// 默认描述文件路径。
pub fn default_descriptor_path() -> PathBuf {
    default_home().join(DESCRIPTOR_FILE)
}

/// 宿主主体：本机账户名（ADR-0007 第 6 条的落地）。
///
/// **只在装配时读**，请求体与请求头不参与判定。这一条就是「请求不得自报主体」的
/// 落点：只要主体来自进程环境，HTTP 客户端既改不了审计归属，也借不到别人的目标可见性。
///
/// 四个刻意的取舍：
/// - **不做名字改写**：不拼 `user-` 前缀、不折叠大小写。库里存的是主体 id，
///   改写会引入一张只有本仓库知道的映射表；映射不存在时失败方式是 404，
///   排查时看不出是「映射问题」还是「确实没权限」。
/// - **不是凭据**：它是归属来源，不是认证。认证只有会话密钥。能改这个环境变量的
///   人本来就能直接改库，所以这里不做防篡改——信任边界是 OS 账户，不是环境变量。
/// - **取不到就是没有**：空串与全空白都算没有，`serve` 因此不装配产品接口、一律 401，
///   而不是回退成 `local-user` 之类的占位主体。占位主体会让每次读取都去查一个
///   不存在的成员，把「装配缺失」写成「没有权限」。
/// - **同一台机器多个成员共用时归属失真**：这是已知限制（支持矩阵要写明），
///   不能靠加一个自报开关来「解决」——那等于把归属交给调用方。
pub fn local_principal_id() -> Option<String> {
    let raw = std::env::var("USERNAME")
        .ok()
        .or_else(|| std::env::var("USER").ok())
        .or_else(|| std::env::var("LOGNAME").ok())?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_string())
}

/// 令牌来源：`RandomState` 由 OS 熵初始化；P0 只用它做本机凭据，不当作密码学承诺。
fn wall_clock_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn random_token(label: &str) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let mut material = Vec::new();
    for round in 0..2u8 {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write(label.as_bytes());
        hasher.write_u32(std::process::id());
        hasher.write_u8(round);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        hasher.write_u128(nanos);
        material.extend_from_slice(&hasher.finish().to_le_bytes());
    }
    bod_core::artifact::sha256_hex(&material)
}

/// 原子写描述文件：同目录临时文件 → 设权限 → fsync → rename。
pub fn write_descriptor(path: &Path, descriptor: &HostDescriptor) -> Result<(), HostError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| HostError::Io(err.to_string()))?;
    }
    let body = serde_json::to_vec_pretty(descriptor)
        .map_err(|err| HostError::Descriptor(err.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = std::fs::File::create(&tmp).map_err(|err| HostError::Io(err.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|err| HostError::Io(err.to_string()))?;
        }
        file.write_all(&body)
            .map_err(|err| HostError::Io(err.to_string()))?;
        file.sync_all()
            .map_err(|err| HostError::Io(err.to_string()))?;
    }
    std::fs::rename(&tmp, path).map_err(|err| HostError::Io(err.to_string()))?;
    Ok(())
}

/// 读取描述文件；不删除失效文件（那是宿主的责任）。
pub fn read_descriptor(path: &Path) -> Result<HostDescriptor, HostError> {
    let text = std::fs::read_to_string(path)
        .map_err(|err| HostError::Descriptor(format!("{}: {err}", path.display())))?;
    let descriptor: HostDescriptor = serde_json::from_str(&text)
        .map_err(|err| HostError::Descriptor(format!("{}: {err}", path.display())))?;
    if descriptor.protocol != PROTOCOL {
        return Err(HostError::Descriptor(format!(
            "协议不符：期望 {PROTOCOL}，实际 {}",
            descriptor.protocol
        )));
    }
    Ok(descriptor)
}

/// 宿主服务端：绑定 → 写描述 → 阻塞服务，直到收到带正确会话密钥的停止请求。
pub struct HostServer {
    listener: TcpListener,
    descriptor: HostDescriptor,
    descriptor_path: PathBuf,
    session_key: String,
    /// 主体会话令牌的签名密钥。只在本进程内存里；重启即失效（ADR-0014）。
    signing_key: String,
    /// 事件源：`GET /_bod/events` 的 SSE 基线订阅从这里读（P6 2.6 / RM06）。
    feed: std::sync::Arc<dyn crate::event_stream::EventFeed>,
    /// Host/Origin 白名单（CR-007）。每个请求进入 handler 前都要过这一关。
    policy: crate::host_guard::HostPolicy,
    /// 是否已收到授权停止（CR-003）。由 `/_bod/shutdown` 的 handler 置位，
    /// `run` 每轮检查。用原子而非 `handle` 返回值，是因为停服属于传输层的
    /// 循环控制，不该由路由层的 `Reply` 表达。
    stopping: AtomicBool,
    /// 产品接口（`/api/v1/*`）的端口 + 请求主体（P8 3.6 B3/B5；切片 1 / 3.1 写端口）。
    ///
    /// **合成一个 `Option`**：有数据源却没有主体、或有主体却没有数据源，
    /// 都是「装配没完成」。拆成两个字段会让「半配置」在类型上合法，
    /// 于是要在一堆 handler 里各判一次。
    ///
    /// `None` 时产品接口一律 401。这不是占位，是刻意的安全默认：装配缺失时
    /// 不回退成「匿名用户」——匿名主体会让权限判定与审计归属同时失真，
    /// 而失真后的记录比没有记录更难查。
    /// 写端口缺省为 `None`：`with_delivery` 只装配读取；生产写宿主走 `with_writable_delivery`。
    delivery: Option<DeliveryMount>,
    /// 产品写请求（`POST`/`PATCH`/`DELETE /api/v1/*`）是否由本进程受理。
    ///
    /// 写宿主为 `true`；显式只读副本为 `false`。未装配产品接口时保持 `false`，
    /// 写请求仍走路由表（401），不冒充「只读副本拒绝」。
    accepts_product_writes: bool,
    /// 启动时生效的隐私配置（切片 1 / 1.3）。只供设置页只读预览；
    /// 本进程没有外发客户端，改变配置不会在这里产生网络请求。
    privacy: crate::config::PrivacyConfig,
    /// 当前占用线程的 SSE 订阅数（ADR-0013 条件 A）。
    subscribers: crate::event_stream::SubscriberGauge,
    /// 验证报告 CAS 根。`record-verification` 由宿主写入，CLI 不再接触。
    cas_root: Option<PathBuf>,
    /// 节点接入点端口；未装配时 `/_bod/node/*` 一律 401。
    node: Option<std::sync::Arc<dyn crate::node_gateway::NodeGateway>>,
    /// 制品 ticket 的公开上传地址前缀（TLS 代理后的地址）。
    node_public_url: String,
    /// 节点接入的独立监听（ADR-0016）。未配置时节点路由仍可挂在控制面端口上做测试。
    node_listener: Option<TcpListener>,
    node_policy: Option<crate::host_guard::HostPolicy>,
    node_address: Option<String>,
}

/// 产品接口装配：读端口必有，写端口只在可写宿主上出现。
struct DeliveryMount {
    read: std::sync::Arc<dyn crate::delivery_api::TrackingRead>,
    write: Option<std::sync::Arc<dyn crate::delivery_api::TrackingWrite>>,
    actor: crate::delivery_api::DeliveryActor,
}

impl HostServer {
    pub fn bind(listen: &str, descriptor_path: &Path, now_ms: i64) -> Result<Self, HostError> {
        Self::bind_with_feed(
            listen,
            descriptor_path,
            now_ms,
            std::sync::Arc::new(crate::event_stream::MemoryFeed::with_capacity(1024)),
        )
    }

    /// 用调用方给的事件源绑定。宿主自身发布的事件也走同一个源，避免两条序列。
    pub fn bind_with_feed(
        listen: &str,
        descriptor_path: &Path,
        now_ms: i64,
        feed: std::sync::Arc<dyn crate::event_stream::EventFeed>,
    ) -> Result<Self, HostError> {
        let listener = TcpListener::bind(listen)
            .map_err(|err| HostError::Io(format!("无法监听 {listen}: {err}")))?;
        let address = listener
            .local_addr()
            .map_err(|err| HostError::Io(err.to_string()))?
            .to_string();
        // 白名单必须在 address 被 move 进描述文件之前算出来：它按实际监听端口构造，
        // 不是拿配置里的 `listen` 字符串猜。
        let policy = crate::host_guard::HostPolicy::for_local_control_plane(&address)
            .map_err(HostError::Io)?;
        let descriptor = HostDescriptor {
            protocol: PROTOCOL.to_string(),
            address,
            pid: std::process::id(),
            instance_id: format!("inst-{}", &random_token("instance")[..16]),
            handshake_token: random_token("handshake"),
            written_at_ms: now_ms,
        };
        let server = Self {
            listener,
            descriptor,
            descriptor_path: descriptor_path.to_path_buf(),
            session_key: random_token("session"),
            signing_key: random_token("subject-token"),
            feed,
            policy,
            stopping: AtomicBool::new(false),
            delivery: None,
            accepts_product_writes: false,
            privacy: crate::config::PrivacyConfig::default(),
            subscribers: crate::event_stream::SubscriberGauge::new(),
            cas_root: None,
            node: None,
            node_public_url: "https://127.0.0.1".to_string(),
            node_listener: None,
            node_policy: None,
            node_address: None,
        };
        write_descriptor(descriptor_path, &server.descriptor)?;
        Ok(server)
    }

    /// 装配宿主拥有的验证报告 CAS 根（`record-verification` 用）。
    ///
    /// 必须在 `run` 之前调用；只在可写宿主上装配。CLI 不传 CAS 路径。
    pub fn with_cas_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.cas_root = Some(root.into());
        self
    }

    /// 装配节点接入点。必须在 `run` 之前调用；只读副本不装配。
    pub fn with_node_gateway(
        mut self,
        gateway: std::sync::Arc<dyn crate::node_gateway::NodeGateway>,
        public_url: impl Into<String>,
    ) -> Self {
        self.node = Some(gateway);
        self.node_public_url = public_url.into();
        self
    }

    /// 绑定节点接入的独立监听。必须在 `run` 之前调用。
    ///
    /// 首版允许回环地址；非回环地址仍需要 ADR-0016 的显式白名单，不能靠通配绑定。
    pub fn bind_node_listener(mut self, listen: &str) -> Result<Self, HostError> {
        let listener = TcpListener::bind(listen)
            .map_err(|err| HostError::Io(format!("节点监听 {listen} 失败：{err}")))?;
        let address = listener
            .local_addr()
            .map_err(|err| HostError::Io(err.to_string()))?
            .to_string();
        let policy =
            crate::host_guard::HostPolicy::for_node_ingress(&address).map_err(HostError::Io)?;
        self.node_listener = Some(listener);
        self.node_policy = Some(policy);
        self.node_address = Some(address);
        Ok(self)
    }

    pub fn node_address(&self) -> Option<&str> {
        self.node_address.as_deref()
    }

    pub(crate) fn node_gateway(
        &self,
    ) -> Option<&std::sync::Arc<dyn crate::node_gateway::NodeGateway>> {
        self.node.as_ref()
    }

    pub(crate) fn node_public_url(&self) -> &str {
        &self.node_public_url
    }

    /// 当前 CAS 根；只读副本或未装配时为 `None`。
    pub fn cas_root(&self) -> Option<&Path> {
        self.cas_root.as_deref()
    }

    /// 追加允许的 Origin（本地开发服务器用）。默认只放行 Tauri 的两种来源。
    ///
    /// 必须在 `run` 之前调用；发布产物不应调用它。
    pub fn allow_origin(&mut self, origin: &str) {
        self.policy = self.policy.clone().with_origin(origin);
    }

    /// 装配产品接口（`/api/v1/*`）的只读端口与请求主体（P8 3.6 B3/B5）。
    ///
    /// **必须在 `run` 之前调用**。不调用时产品接口一律 401 `BOD_API_DENIED`，
    /// 理由见字段 `delivery` 的说明——装配缺失不等于「匿名用户可以访问」。
    ///
    /// 主体（`DeliveryActor`）由宿主决定从哪来：本机单用户配置、会话 → 成员映射、
    /// 或请求头自报，是三种不同的产品选择，接口层不预设。这里只要求传进来的
    /// 是一个确定的主体，不是一个可缺省的东西。
    pub fn with_delivery(
        mut self,
        tracking: std::sync::Arc<dyn crate::delivery_api::TrackingRead>,
        actor: crate::delivery_api::DeliveryActor,
    ) -> Self {
        self.delivery = Some(DeliveryMount {
            read: tracking,
            write: None,
            actor,
        });
        self.accepts_product_writes = true;
        self
    }

    /// 装配只读副本：可以查询，产品写请求在分发前被拒，不进入写 handler。
    pub fn with_readonly_delivery(
        mut self,
        tracking: std::sync::Arc<dyn crate::delivery_api::TrackingRead>,
        actor: crate::delivery_api::DeliveryActor,
    ) -> Self {
        self.delivery = Some(DeliveryMount {
            read: tracking,
            write: None,
            actor,
        });
        self.accepts_product_writes = false;
        self
    }

    /// 装配可写产品接口。读与写必须指向同一把库锁。生产 `bod serve --db` 走这里。
    pub fn with_writable_delivery(
        mut self,
        tracking: std::sync::Arc<dyn crate::delivery_api::TrackingRead>,
        writing: std::sync::Arc<dyn crate::delivery_api::TrackingWrite>,
        actor: crate::delivery_api::DeliveryActor,
    ) -> Self {
        self.delivery = Some(DeliveryMount {
            read: tracking,
            write: Some(writing),
            actor,
        });
        self.accepts_product_writes = true;
        self
    }

    /// 本进程是否受理产品写请求。只读副本为 `false`。
    pub fn accepts_product_writes(&self) -> bool {
        self.accepts_product_writes
    }

    /// 用启动时生效的配置装配隐私口径。只影响预览，不触发外发。
    pub fn with_privacy(mut self, privacy: &crate::config::PrivacyConfig) -> Self {
        self.privacy = privacy.clone();
        self
    }

    /// 当前生效的隐私配置，供设置页只读预览。
    pub fn privacy_config(&self) -> &crate::config::PrivacyConfig {
        &self.privacy
    }

    /// 并发 SSE 订阅计数。`run` 会消耗 `self`，观测方在启动前 `clone` 这一份。
    pub fn sse_subscribers(&self) -> crate::event_stream::SubscriberGauge {
        self.subscribers.clone()
    }

    /// 当前占用线程的 SSE 订阅数。条件 A 的输入。
    pub fn live_sse_subscribers(&self) -> usize {
        self.subscribers.live()
    }

    /// 产品接口的只读端口。未装配时为 `None`。
    pub fn tracking_read(&self) -> Option<&dyn crate::delivery_api::TrackingRead> {
        self.delivery.as_ref().map(|mount| mount.read.as_ref())
    }

    /// 产品接口的写端口。只读副本与未接线的写宿主为 `None`。
    pub fn tracking_write(&self) -> Option<&dyn crate::delivery_api::TrackingWrite> {
        self.delivery
            .as_ref()
            .and_then(|mount| mount.write.as_deref())
    }

    /// 产品接口使用的请求主体。未装配时为 `None`。
    pub fn delivery_actor(&self) -> Option<&crate::delivery_api::DeliveryActor> {
        self.delivery.as_ref().map(|mount| &mount.actor)
    }

    pub(crate) fn subject_signing_key(&self) -> &str {
        &self.signing_key
    }

    pub(crate) fn instance_id(&self) -> &str {
        self.descriptor.instance_id.as_str()
    }

    /// 解析本次请求的主体。返回 `(主体, 是否允许纯会话密钥)`。
    ///
    /// 过期/撤销/伪造/跨公司一律 `Err(())`（对外 401，不细分）；
    /// 有有效凭据即关掉 OS 身份回退（ADR-0014 第 6 条）。
    fn resolve_subject(
        &self,
        request: &Request,
    ) -> Result<(Option<crate::http_router::AuthenticatedSubject>, bool), ()> {
        let Some(mount) = self.delivery.as_ref() else {
            return Ok((None, true));
        };
        let company = mount.actor.company_id.as_str();
        let now = wall_clock_ms();
        let reader = mount.read.as_ref();
        if let Some(token) = request.bearer_token() {
            if token.starts_with(crate::subject_credential::TOKEN_PREFIX) {
                let claims = crate::subject_credential::verify_token(
                    token,
                    &self.signing_key,
                    &self.descriptor.instance_id,
                    now,
                )
                .ok_or(())?;
                if claims.co != company {
                    return Err(());
                }
                let row = reader
                    .subject_credential(company, &claims.cid)
                    .map_err(|_| ())?
                    .ok_or(())?;
                if !row.is_active(now) {
                    return Err(());
                }
                let subject = crate::http_router::AuthenticatedSubject {
                    company_id: company.to_string(),
                    principal: row.principal().ok_or(())?,
                };
                return Ok((Some(subject), true));
            }
            if token.starts_with(crate::subject_credential::CREDENTIAL_PREFIX) {
                // 长期凭据只在换令牌路由使用；这里不当已认证主体。
                return Ok((None, true));
            }
        }
        let active = reader
            .active_subject_credential_count(company, now)
            .map_err(|_| ())?;
        Ok((None, active == 0))
    }

    /// 当前 Host/Origin 白名单，供测试与诊断读取。
    pub fn policy(&self) -> &crate::host_guard::HostPolicy {
        &self.policy
    }

    pub fn address(&self) -> String {
        self.descriptor.address.clone()
    }

    pub fn descriptor(&self) -> &HostDescriptor {
        &self.descriptor
    }

    /// 阻塞服务。返回 `Ok(())` 表示收到授权停止；描述文件随之移除。
    pub fn run(self) -> Result<(), HostError> {
        let server = std::sync::Arc::new(self);
        let node_listener = server
            .node_listener
            .as_ref()
            .map(|listener| listener.try_clone())
            .transpose()
            .map_err(|err| HostError::Io(err.to_string()))?;
        if let Some(listener) = node_listener {
            let server = std::sync::Arc::clone(&server);
            let policy = server.node_policy.clone().expect("节点监听与策略同时装配");
            std::thread::spawn(move || {
                for incoming in listener.incoming() {
                    if server.stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = incoming else {
                        continue;
                    };
                    if let Err(err) = server.handle_with(stream, &policy, true) {
                        tracing::warn!(
                            target: "bod.node_ingress",
                            error = %err,
                            "节点连接失败"
                        );
                    }
                }
            });
        }
        let listener = server
            .listener
            .try_clone()
            .map_err(|err| HostError::Io(err.to_string()))?;
        for incoming in listener.incoming() {
            let Ok(stream) = incoming else {
                continue;
            };
            if let Err(err) = server.handle_with(stream, &server.policy, false) {
                tracing::warn!(
                    target: "bod.control_plane",
                    error = %err,
                    "控制面连接失败"
                );
            }
            if server.stopping.load(Ordering::SeqCst) {
                break;
            }
        }
        let _ = std::fs::remove_file(&server.descriptor_path);
        Ok(())
    }

    fn handle_with(
        &self,
        mut stream: TcpStream,
        policy: &crate::host_guard::HostPolicy,
        node_only: bool,
    ) -> Result<bool, HostError> {
        let started = Instant::now();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        let request = read_request(&mut stream)?;
        // 关联 ID 在读请求之后生成：畸形请求没有可归类的路径，只记连接级错误。
        let correlation_id = next_correlation_id(&self.descriptor.instance_id);
        let method = request.method.clone();
        let path = request.path_only().to_string();
        // CR-007：Host/Origin 在路由与鉴权之前先过。拒绝发生在这一层，
        // 后面的 handler 就不会被攻击者可控的请求碰到。
        let hosts = request.header_values("host");
        let origins = request.header_values("origin");
        if let Err(rejection) = policy.check(&hosts, &origins) {
            log_request(
                &correlation_id,
                &method,
                &path,
                403,
                RequestOutcome::RejectedHost,
                started.elapsed(),
            );
            // 拒绝路径一律不回 CORS 头：回显等于告诉浏览器「这个来源可以读」，
            // 而这里恰恰判定它不干净（典型是 DNS rebinding 带来的外部 Host）。
            respond_dto(
                &mut stream,
                403,
                &ErrorResponse::with_reason(rejection.code(), rejection.explain()),
                None,
            )?;
            return Ok(!self.stopping.load(Ordering::SeqCst));
        }

        // 通过 Host/Origin 校验才谈得上回显。`cors_origin` 只认恰好一个白名单来源，
        // 没有 Origin 的客户端（CLI、Tauri 的 Rust 侧）得到 `None`。
        // 取成 owned：`request` 随后要 move 进路由，借用会跨不过那道边界。
        let cors = policy.cors_origin(&origins).map(str::to_string);
        if node_only && !path.starts_with("/_bod/node/") {
            respond(&mut stream, 404, r#"{"error":"BOD_NOT_FOUND"}"#, None)?;
            return Ok(!self.stopping.load(Ordering::SeqCst));
        }

        // 浏览器预检：必须在路由之前短路。走到路由表只会得到 404（没有 OPTIONS 条目），
        // 浏览器据此判定预检失败，页面永远发不出真正的请求。这里也不触发任何写。
        if method == "OPTIONS" {
            log_request(
                &correlation_id,
                &method,
                &path,
                204,
                RequestOutcome::Allowed,
                started.elapsed(),
            );
            respond_preflight(&mut stream, cors.as_deref())?;
            return Ok(!self.stopping.load(Ordering::SeqCst));
        }

        // 只读副本的产品写请求在分发前拒绝：不进 planned 的 501，也不进 3.x 的写 handler。
        // 按前缀 + 方法判断，不按路径逐条分支。控制面 `/_bod/*` 仍可握手与停止。
        if self.delivery.is_some()
            && !self.accepts_product_writes
            && path.starts_with(crate::delivery_api::PREFIX)
            && matches!(
                Method::parse(&method),
                Some(Method::Post | Method::Patch | Method::Delete)
            )
        {
            log_request(
                &correlation_id,
                &method,
                &path,
                403,
                RequestOutcome::ReadOnly,
                started.elapsed(),
            );
            respond_dto(
                &mut stream,
                403,
                &ErrorResponse::code(PRODUCT_WRITE_DENIED),
                cors.as_deref(),
            )?;
            return Ok(!self.stopping.load(Ordering::SeqCst));
        }

        // CR-003：匹配与鉴权交给 http_router，本函数只剩读请求与写响应。
        //
        // 两张路由表按前缀分流，而不是「先查控制面再查产品接口」：后者要把
        // `Request` 克隆一份才能重试，且会让「哪些路径归产品接口」变成隐式结果。
        // 前缀与路由表的一致性由 `openapi_contract` 的测试守着。
        let product = path.starts_with(crate::delivery_api::PREFIX);
        let (subject, session_auth_allowed) = if product {
            match self.resolve_subject(&request) {
                Ok(value) => value,
                Err(()) => {
                    log_request(
                        &correlation_id,
                        &method,
                        &path,
                        401,
                        RequestOutcome::DeniedAuth,
                        started.elapsed(),
                    );
                    respond_dto(
                        &mut stream,
                        401,
                        &ErrorResponse::code(crate::delivery_api::DENIED_CODE),
                        cors.as_deref(),
                    )?;
                    return Ok(!self.stopping.load(Ordering::SeqCst));
                }
            }
        } else {
            (None, true)
        };
        let routes = if product {
            crate::delivery_api::routes()
        } else {
            ROUTES
        };
        match crate::http_router::dispatch(
            routes,
            self,
            &self.session_key,
            subject,
            session_auth_allowed,
            request,
        ) {
            Outcome::Reply(Reply::Json { status, value }) => {
                log_request(
                    &correlation_id,
                    &method,
                    &path,
                    status,
                    outcome_for_json_status(status),
                    started.elapsed(),
                );
                respond(&mut stream, status, &value.to_string(), cors.as_deref())?;
            }
            Outcome::Reply(Reply::Bytes {
                status,
                content_type,
                headers,
                body,
            }) => {
                log_request(
                    &correlation_id,
                    &method,
                    &path,
                    status,
                    outcome_for_json_status(status),
                    started.elapsed(),
                );
                respond_bytes(
                    &mut stream,
                    status,
                    content_type,
                    &headers,
                    &body,
                    cors.as_deref(),
                )?;
            }
            Outcome::Reply(Reply::Upgrade { handle }) => {
                log_request(
                    &correlation_id,
                    &method,
                    &path,
                    101,
                    RequestOutcome::Upgraded,
                    started.elapsed(),
                );
                // 订阅是长连接：放到独立线程，否则会把健康检查与停止请求堵在队列里。
                std::thread::spawn(move || handle(stream));
            }
            Outcome::Failed(err) => {
                log_request(
                    &correlation_id,
                    &method,
                    &path,
                    err.status,
                    RequestOutcome::Failed,
                    started.elapsed(),
                );
                respond_dto(
                    &mut stream,
                    err.status,
                    &match err.reason {
                        Some(reason) => ErrorResponse::with_reason(err.code, reason),
                        None => ErrorResponse::code(err.code),
                    },
                    cors.as_deref(),
                )?;
            }
            Outcome::Unauthorized(code) => {
                log_request(
                    &correlation_id,
                    &method,
                    &path,
                    401,
                    RequestOutcome::DeniedAuth,
                    started.elapsed(),
                );
                respond_dto(
                    &mut stream,
                    401,
                    &ErrorResponse::code(code),
                    cors.as_deref(),
                )?;
            }
            // 方法不对与路径不存在对外同答 404：既有客户端按 404 处理，
            // 本次不引入 405，以免改变可观测行为（理由见 spec-note）。
            Outcome::MethodNotAllowed | Outcome::NotFound => {
                log_request(
                    &correlation_id,
                    &method,
                    &path,
                    404,
                    RequestOutcome::NotFound,
                    started.elapsed(),
                );
                respond_dto(
                    &mut stream,
                    404,
                    &ErrorResponse::code("BOD_NOT_FOUND"),
                    cors.as_deref(),
                )?;
            }
        }
        Ok(!self.stopping.load(Ordering::SeqCst))
    }
}

/// 请求结局。与 HTTP 状态码分开：同一个 403 可能来自 Host 校验或业务拒绝，
/// 观测时要分得清（§9「分别呈现阻塞原因」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestOutcome {
    Allowed,
    Upgraded,
    DeniedAuth,
    RejectedHost,
    /// 显式只读副本拒绝产品写请求。
    ReadOnly,
    Failed,
    NotFound,
}

impl RequestOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Upgraded => "upgraded",
            Self::DeniedAuth => "denied_auth",
            Self::RejectedHost => "rejected_host",
            Self::ReadOnly => "read_only",
            Self::Failed => "failed",
            Self::NotFound => "not_found",
        }
    }
}

/// 200 段是成功，其余走 `Reply::Json` 的状态（3xx/1xx）既不是成功也不是失败，按 Failed 记。
/// 抽成纯函数是为了能直接测：日志写出去就看不见了，断言只能落在算出来的结局上。
fn outcome_for_json_status(status: u16) -> RequestOutcome {
    if (200..300).contains(&status) {
        RequestOutcome::Allowed
    } else {
        RequestOutcome::Failed
    }
}

/// 请求关联 ID：`req-<实例短号>-<进程内序号>`。
///
/// 用序号而不是随机串：同一进程内的顺序可读可排，排查「两条并发请求谁先到」时才有用；
/// 随机串在那种场景下等于没给。实例短号防止多实例日志汇总到一处时撞号。
fn next_correlation_id(instance_id: &str) -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let suffix = instance_id.strip_prefix("inst-").unwrap_or(instance_id);
    // `get` 而不是切片：实例 ID 由本模块生成、必然是 hex，
    // 但这里是日志路径，不该有 panic 的可能。
    let short = suffix.get(..8).unwrap_or(suffix);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1;
    format!("req-{short}-{sequence}")
}

/// 记一条控制面请求日志。
///
/// **只允许** method、path、status、outcome、耗时与关联 ID。
/// 请求头、请求体、查询串都不进日志：日志是最容易泄露令牌的地方，
/// 而这里恰好有握手令牌与 Bearer 密钥经过。
fn log_request(
    correlation_id: &str,
    method: &str,
    path: &str,
    status: u16,
    outcome: RequestOutcome,
    elapsed: Duration,
) {
    let elapsed_ms = elapsed.as_millis() as u64;
    match outcome {
        // 拒绝是安全事件：留给 warn，默认级别下也能看到。
        RequestOutcome::DeniedAuth | RequestOutcome::RejectedHost | RequestOutcome::ReadOnly => {
            tracing::warn!(
            target: "bod.control_plane",
            correlation_id,
            method,
            path,
            status,
            outcome = outcome.as_str(),
            elapsed_ms,
            "控制面请求被拒绝"
            );
        }
        _ => tracing::info!(
            target: "bod.control_plane",
            correlation_id,
            method,
            path,
            status,
            outcome = outcome.as_str(),
            elapsed_ms,
            "控制面请求"
        ),
    }
}

fn node_schema_pairing_request() -> serde_json::Value {
    crate::node_api::schema("PairingRequest")
}
fn node_schema_pairing_status() -> serde_json::Value {
    crate::node_api::schema("PairingStatus")
}
fn node_schema_register() -> serde_json::Value {
    crate::node_api::schema("Register")
}
fn node_schema_registered() -> serde_json::Value {
    crate::node_api::schema("Registered")
}
fn node_schema_claim() -> serde_json::Value {
    crate::node_api::schema("Claim")
}
fn node_schema_assignment() -> serde_json::Value {
    crate::node_api::schema("Assignment")
}
fn node_schema_lease_renew() -> serde_json::Value {
    crate::node_api::schema("LeaseRenew")
}
fn node_schema_lease_renewed() -> serde_json::Value {
    crate::node_api::schema("LeaseRenewed")
}
fn node_schema_batch_ack() -> serde_json::Value {
    crate::node_api::schema("BatchAck")
}
fn node_schema_ticket_request() -> serde_json::Value {
    crate::node_api::schema("ArtifactTicketRequest")
}
fn node_schema_ticket() -> serde_json::Value {
    crate::node_api::schema("ArtifactTicket")
}
fn node_schema_upload_accepted() -> serde_json::Value {
    serde_json::json!({"type": "object", "required": ["ok"], "properties": {"ok": {"type": "boolean", "const": true}}})
}
fn node_schema_result() -> serde_json::Value {
    crate::node_api::schema("Result")
}
fn node_schema_key_rotate() -> serde_json::Value {
    crate::node_api::schema("KeyRotate")
}
fn node_schema_key_rotated() -> serde_json::Value {
    crate::node_api::schema("KeyRotated")
}
fn node_schema_downlink() -> serde_json::Value {
    crate::node_api::schema("DownlinkPoll")
}

/// 控制面路由表。**加端点只改这里**，不需要动 `handle`。
///
/// 顺序不敏感：`http_router::match_route` 先扫静态模式再扫参数模式，
/// 所以将来 `/api/v1/feedback-receipts/summary` 不会被 `{id}` 吃掉。
///
/// 每条都必须声明 `auth`、`note` 与 `contract`：声明缺失编译不过，理由为空则
/// 测试不过。`contract` 与路由同表是刻意的——「实现」与「文档」分开维护时，
/// 第十个端点之后必然漂移，而 §6/§11 合计还有 10 个端点要落地。
static ROUTES: &[Route<HostServer>] = &[
    Route {
        method: Method::Get,
        pattern: "/_bod/health",
        auth: Auth::Public,
        note: "存活探测只回协议名、实例 ID 与 pid，不含令牌与业务事实",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "存活探测",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "存活事实：协议名、实例 ID 与 pid",
                Some(ContractBody::json(
                    "HealthResponse",
                    crate::openapi::schema_of::<HealthResponse>,
                )),
            )],
        },
        handler: route_health,
    },
    Route {
        method: Method::Get,
        pattern: "/_bod/events",
        auth: Auth::InHandler("BOD_STREAM_DENIED"),
        note: "令牌在 Authorization 头；额外拒绝查询串令牌与非法游标，需按原因分别说明",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "订阅事件流（SSE）",
            request: None,
            query: &[
                QueryParam {
                    name: "cursor",
                    description: "起始游标；同时带 Last-Event-ID 头时以头为准",
                    required: false,
                },
                QueryParam {
                    name: "follow",
                    description: "`0` 表示只回放历史不跟随；缺省跟随",
                    required: false,
                },
                QueryParam {
                    name: "max_ms",
                    description: "单次连接最长毫秒数，缺省 30000，夹在 100..=60000",
                    required: false,
                },
                QueryParam {
                    name: "heartbeat_ms",
                    description: "心跳间隔毫秒，缺省 1000，夹在 20..=10000",
                    required: false,
                },
            ],
            responses: &[ContractResponse::new(
                200,
                "SSE 帧流；鉴权失败时先回 401 再断开，不会以流内事件表达错误",
                Some(ContractBody::EventStream),
            )],
        },
        handler: route_events,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/handshake",
        auth: Auth::InHandler("BOD_HANDSHAKE_DENIED"),
        note: "客户端此刻还没有会话密钥，令牌在请求体 handshake_token 字段",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "用一次性握手令牌换取会话密钥",
            request: Some(ContractBody::json(
                "HandshakeRequest",
                crate::openapi::schema_of::<HandshakeRequest>,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "会话密钥与控制面身份；密钥只出现在这个响应里",
                Some(ContractBody::json(
                    "HandshakeResponse",
                    crate::openapi::schema_of::<HandshakeResponse>,
                )),
            )],
        },
        handler: route_handshake,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/shutdown",
        auth: Auth::Bearer("BOD_SHUTDOWN_DENIED"),
        note: "只认 Authorization: Bearer 会话密钥，分发前统一校验",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "授权停止宿主",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "已置位停止意图；进程退出需另看描述文件是否消失",
                Some(ContractBody::json(
                    "ShutdownResponse",
                    crate::openapi::schema_of::<ShutdownResponse>,
                )),
            )],
        },
        handler: route_shutdown,
    },
    // ---- bod-execution/v1 节点接入点（P6 2.10—2.16）----
    // 令牌位置：配对码/设备令牌/运行令牌/上传凭据都在 Authorization 头（配对请求体里的
    // pairing_code 是唯一例外，由 handler 读取）；因此全部是 InHandler。
    Route {
        method: Method::Post,
        pattern: "/_bod/node/pairing",
        auth: Auth::InHandler("BOD_NODE_PAIRING_REJECTED"),
        note: "配对码在请求体 pairing_code；校验通过后登记待批准公钥",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "提交节点配对请求",
            request: Some(ContractBody::json(
                "NodePairingRequest",
                node_schema_pairing_request,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "PairingStatus",
                Some(ContractBody::json(
                    "NodePairingStatus",
                    node_schema_pairing_status,
                )),
            )],
        },
        handler: crate::node_api::pairing_request,
    },
    Route {
        method: Method::Get,
        pattern: "/_bod/node/pairing/{request_id}",
        auth: Auth::InHandler("BOD_NODE_PAIRING_REJECTED"),
        note: "Authorization Bearer 携带配对码；批准后设备令牌只在一次响应里出现",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "查询配对状态",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "PairingStatus",
                Some(ContractBody::json(
                    "NodePairingStatus",
                    node_schema_pairing_status,
                )),
            )],
        },
        handler: crate::node_api::pairing_status,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/register",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "设备令牌只经 Authorization 头；公钥必须与配对记录一致",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "注册节点与适配器",
            request: Some(ContractBody::json("NodeRegister", node_schema_register)),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "Registered",
                Some(ContractBody::json("NodeRegistered", node_schema_registered)),
            )],
        },
        handler: crate::node_api::register,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/claim",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "设备令牌；按项目与适配器交集原子认领，一台节点同时只有一个在途 Assignment",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "原子领取任务",
            request: Some(ContractBody::json("NodeClaim", node_schema_claim)),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "Assignment 或 ClaimEmpty",
                Some(ContractBody::json("NodeAssignment", node_schema_assignment)),
            )],
        },
        handler: crate::node_api::claim,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/lease/renew",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "运行令牌；续租同时重签运行令牌，旧令牌立即失效",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "续租并重签运行令牌",
            request: Some(ContractBody::json(
                "NodeLeaseRenew",
                node_schema_lease_renew,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "LeaseRenewed",
                Some(ContractBody::json(
                    "NodeLeaseRenewed",
                    node_schema_lease_renewed,
                )),
            )],
        },
        handler: crate::node_api::renew,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/events",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "运行令牌；先验批次与逐事件签名，再判幂等与四元组水位",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "提交签名事件批次",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "BatchAck",
                Some(ContractBody::json("NodeBatchAck", node_schema_batch_ack)),
            )],
        },
        handler: crate::node_api::events,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/artifacts/ticket",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "运行令牌；票据绑定节点、运行、代次、文件名、大小与摘要，上传凭据一次性",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "申请制品上传票据",
            request: Some(ContractBody::json(
                "NodeArtifactTicketRequest",
                node_schema_ticket_request,
            )),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "ArtifactTicket",
                Some(ContractBody::json("NodeArtifactTicket", node_schema_ticket)),
            )],
        },
        handler: crate::node_api::artifact_ticket,
    },
    Route {
        method: Method::Put,
        pattern: "/_bod/node/artifacts/upload/{ticket_id}",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "一次性上传凭据只经 Authorization 头；URL 本身不含凭据",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "上传制品内容",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "上传成功",
                Some(ContractBody::json(
                    "NodeUploadAccepted",
                    node_schema_upload_accepted,
                )),
            )],
        },
        handler: crate::node_api::artifact_upload,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/result",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "运行令牌；Completed 仍只是候选结果，宿主不在此处验收",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "提交运行结果",
            request: Some(ContractBody::json("NodeResult", node_schema_result)),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "已记录",
                Some(ContractBody::json("NodeBatchAck", node_schema_batch_ack)),
            )],
        },
        handler: crate::node_api::result,
    },
    Route {
        method: Method::Get,
        pattern: "/_bod/node/context/{run_id}",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "运行令牌；响应带 Bod-Content-Digest，非本运行或摘要不符拒绝",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "取回 bod-context/v1 上下文包",
            request: None,
            query: &[
                crate::http_router::QueryParam {
                    name: "attempt",
                    description: "尝试号",
                    required: true,
                },
                crate::http_router::QueryParam {
                    name: "generation",
                    description: "代次",
                    required: true,
                },
            ],
            responses: &[ContractResponse::new(200, "application/octet-stream", None)],
        },
        handler: crate::node_api::context,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/keys/rotate",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "设备令牌 + 旧私钥签名 proof；新公钥登记后旧钥结清，旧钥签名的批次此后拒绝",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "轮换节点签名公钥",
            request: Some(ContractBody::json("NodeKeyRotate", node_schema_key_rotate)),
            query: &[],
            responses: &[ContractResponse::new(
                200,
                "KeyRotated",
                Some(ContractBody::json(
                    "NodeKeyRotated",
                    node_schema_key_rotated,
                )),
            )],
        },
        handler: crate::node_api::rotate_key,
    },
    Route {
        method: Method::Get,
        pattern: "/_bod/node/poll",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "设备令牌；长轮询应答与 SSE 共用同一游标",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "拉取下行消息",
            request: None,
            query: &[crate::http_router::QueryParam {
                name: "cursor",
                description: "最后确认游标",
                required: false,
            }],
            responses: &[ContractResponse::new(
                200,
                "DownlinkPoll",
                Some(ContractBody::json("NodeDownlinkPoll", node_schema_downlink)),
            )],
        },
        handler: crate::node_api::poll,
    },
    Route {
        method: Method::Get,
        pattern: "/_bod/node/stream",
        auth: Auth::InHandler("BOD_NODE_TOKEN_INVALID"),
        note: "设备令牌；SSE 与 poll 共用游标，事件名为消息名",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "订阅节点下行消息",
            request: None,
            query: &[crate::http_router::QueryParam {
                name: "cursor",
                description: "最后确认游标",
                required: false,
            }],
            responses: &[ContractResponse::new(
                200,
                "text/event-stream",
                Some(ContractBody::EventStream),
            )],
        },
        handler: crate::node_api::stream,
    },
    // 宿主内管理入口：配对码、批准、任务入队与意图裁定。只认本机会话密钥。
    Route {
        method: Method::Post,
        pattern: "/_bod/node/pairing-codes",
        auth: Auth::Bearer("BOD_NODE_ADMIN_DENIED"),
        note: "只有本机管理会话能生成配对码；码只返回一次，库中只存哈希",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "生成一次性配对码",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(200, "配对码与到期时间", None)],
        },
        handler: crate::node_api::mint_pairing_code,
    },
    Route {
        method: Method::Get,
        pattern: "/_bod/node/pairings",
        auth: Auth::Bearer("BOD_NODE_ADMIN_DENIED"),
        note: "待批准列表含公钥指纹，不含私钥或令牌",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "列出待批准配对",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(200, "待批准列表", None)],
        },
        handler: crate::node_api::list_pairings,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/pairings/{request_id}/approve",
        auth: Auth::Bearer("BOD_NODE_ADMIN_DENIED"),
        note: "批准人核对公钥指纹后授权项目；设备令牌由节点轮询取走",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "批准配对",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(200, "已批准", None)],
        },
        handler: crate::node_api::approve_pairing,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/pairings/{request_id}/reject",
        auth: Auth::Bearer("BOD_NODE_ADMIN_DENIED"),
        note: "拒绝后节点停止，不自动重试",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "拒绝配对",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(200, "已拒绝", None)],
        },
        handler: crate::node_api::reject_pairing,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/assignments",
        auth: Auth::Bearer("BOD_NODE_ADMIN_DENIED"),
        note: "任务入队仍由宿主单写；节点只能通过 Claim 取得，不能自报项目或租约",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "为节点接入点排队一个 Assignment",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(201, "已入队", None)],
        },
        handler: crate::node_api::enqueue_assignment,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/assignments/{assignment_id}/cancel",
        auth: Auth::Bearer("BOD_NODE_ADMIN_DENIED"),
        note: "Cancel 只表示请求已送达；节点仍须以状态事件与 Result 确认是否停止",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "请求取消节点任务",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(200, "Cancel", None)],
        },
        handler: crate::node_api::cancel_assignment,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/nodes/{node_id}/revoke",
        auth: Auth::Bearer("BOD_NODE_ADMIN_DENIED"),
        note: "缺 key_ids 撤销整个设备并关闭通道；带 key_ids 只撤销列出的签名公钥",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "撤销节点或公钥",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(200, "Revoke", None)],
        },
        handler: crate::node_api::revoke_node,
    },
    Route {
        method: Method::Get,
        pattern: "/_bod/node/intents",
        auth: Auth::Bearer("BOD_NODE_ADMIN_DENIED"),
        note: "待决意图只读；裁定必须走下一端点，不能由节点自报",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "列出意图",
            request: None,
            query: &[crate::http_router::QueryParam {
                name: "run_id",
                description: "按运行筛选",
                required: false,
            }],
            responses: &[ContractResponse::new(200, "意图列表", None)],
        },
        handler: crate::node_api::list_intents,
    },
    Route {
        method: Method::Post,
        pattern: "/_bod/node/intents/{intent_id}/decide",
        auth: Auth::Bearer("BOD_NODE_ADMIN_DENIED"),
        note: "裁定由宿主分配 intent_id 并绑定 request_digest；allow 必须带到期时间",
        contract: Contract {
            status: crate::http_router::Implementation::Served,
            summary: "裁定意图",
            request: None,
            query: &[],
            responses: &[ContractResponse::new(200, "已裁定", None)],
        },
        handler: crate::node_api::decide_intent,
    },
];

/// 路由表的只读视图，给契约测试用（**只含控制面**）。
///
/// 不暴露可变入口：路由表是 `static`，`&'static []` 本身不可变，
/// 这个函数只是把「有哪些路由」变成可断言的公开事实。
pub fn contract_routes() -> &'static [Route<HostServer>] {
    ROUTES
}

/// 生成文档时用到的**全部**路由：控制面 + 产品接口（§11 冻结的 6 个操作）。
///
/// 与 `contract_routes()` 分开，是因为两者的使用场景不同：
/// 结构性断言要覆盖整份文档，而「控制面只有这 4 条」这类断言要看单张表。
pub fn documented_routes() -> Vec<&'static Route<HostServer>> {
    ROUTES
        .iter()
        .chain(crate::delivery_api::routes().iter())
        .collect()
}

/// 生成控制面 OpenAPI 3.1 文档。
///
/// 返回 `Err` 表示路由表自身不自洽（重复路由、悬空组件、手写 401），
/// 属于编程错误——契约测试会先在 CI 里失败，不会等到客户端拿到坏文档。
pub fn openapi_document() -> Result<serde_json::Value, String> {
    crate::openapi::document_many(
        ROUTES.iter().chain(crate::delivery_api::routes().iter()),
        crate::openapi::Info {
            title: "bod 控制面与产品接口",
            version: PROTOCOL,
            description: "本机控制面（/_bod/*）与产品接口（/api/v1/*）的同一份契约。\
                          文档由路由表与 DTO 生成，不手写。\
                          `x-bod-status=planned` 表示路径已冻结、实现未落地，请求会得到 501。",
        },
    )
}

fn route_health(state: &HostServer, _endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    Ok(Reply::ok(host_api::encode(&HealthResponse {
        ok: true,
        protocol: PROTOCOL,
        instance_id: state.descriptor.instance_id.clone(),
        pid: state.descriptor.pid,
    })?))
}

fn route_events(state: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    let feed = std::sync::Arc::clone(&state.feed);
    let session_key = state.session_key.clone();
    let subscribers = state.subscribers.clone();
    let request = endpoint.request;
    Ok(Reply::upgrade(Box::new(move |stream| {
        if let Err(err) = stream_events(feed, &session_key, subscribers, stream, &request) {
            // 客户端断开是正常结束，但其它错误要留痕；错误里不含凭据。
            eprintln!("订阅结束：{err}");
        }
    })))
}

fn route_handshake(state: &HostServer, endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    // 缺字段、类型不对、JSON 畸形都落到同一个 401：不区分原因，
    // 免得把「令牌错」与「请求畸形」的差别变成探测手段。
    let token = serde_json::from_str::<HandshakeRequest>(&endpoint.request.body)
        .ok()
        .map(|request| request.handshake_token);
    match token {
        Some(token) if token_eq(&token, &state.descriptor.handshake_token) => {
            Ok(Reply::ok(host_api::encode(&HandshakeResponse {
                protocol: PROTOCOL,
                instance_id: state.descriptor.instance_id.clone(),
                pid: state.descriptor.pid,
                session_key: state.session_key.clone(),
            })?))
        }
        _ => Err(RouteError::new(401, "BOD_HANDSHAKE_DENIED")),
    }
}

fn route_shutdown(state: &HostServer, _endpoint: EndpointRequest) -> Result<Reply, RouteError> {
    state.stopping.store(true, Ordering::SeqCst);
    Ok(Reply::ok(host_api::encode(&ShutdownResponse {
        stopping: true,
    })?))
}

/// `GET /_bod/events` 的实现：把补齐计划写成 SSE 帧，必要时保活并继续推送增量。
///
/// 三条如实边界：
/// - 鉴权只认 `Authorization: Bearer`，不接受查询串令牌；
/// - 需要整体重订阅时**立刻结束**，不发心跳伪装成正常订阅；
/// - 写失败（客户端慢/断）就结束，游标由客户端下次带 `Last-Event-ID` 回来补。
fn stream_events(
    feed: std::sync::Arc<dyn crate::event_stream::EventFeed>,
    session_key: &str,
    subscribers: crate::event_stream::SubscriberGauge,
    mut stream: TcpStream,
    request: &Request,
) -> Result<(), HostError> {
    use crate::event_stream::{
        CursorRequest, DEFAULT_BACKLOG_LIMIT, DEFAULT_RETRY_MS, StreamFrame, StreamStats,
        authorize_stream, plan_stream, render_plan,
    };

    let auth = authorize_stream(
        request.header("authorization"),
        request.has_query_token(),
        session_key,
        token_eq,
    );
    if !auth.is_authorized() {
        // 事件流在独立线程里跑，拿不到本连接的 CORS 回显；而浏览器侧的 EventSource
        // 恰好需要这个头。屏幕 3.1 不用事件流，所以这里先如实传 `None`——
        // 等 6.4/6.6 真要订阅时把 `cors` 一并带进线程，而不是假装已经支持。
        respond_dto(
            &mut stream,
            401,
            &ErrorResponse::with_reason("BOD_STREAM_DENIED", auth.explain()),
            None,
        )?;
        return Ok(());
    }

    let cursor = CursorRequest::resolve(
        request.header("last-event-id"),
        request.query_param("cursor"),
        None,
    );
    let plan = plan_stream(&*feed, &cursor, false, DEFAULT_BACKLOG_LIMIT);
    let follow = request.query_param("follow") != Some("0");
    let max_ms = request
        .query_param("max_ms")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(30_000)
        .clamp(100, 60_000);
    let heartbeat_ms = request
        .query_param("heartbeat_ms")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(1_000)
        .clamp(20, 10_000);

    begin_stream(&mut stream)?;
    // 鉴权通过并写出 SSE 头之后才算一则并发订阅。401 不占条件 A 的计数。
    let _lease = subscribers.enter();
    let mut stats = StreamStats::default();
    for frame in render_plan(&plan, DEFAULT_RETRY_MS) {
        write_frame(&mut stream, &frame)?;
        stats.record_frame(&frame);
    }
    if plan.is_resync() || !follow {
        return Ok(());
    }

    // 继续跟随：有新事件就推增量，没有就心跳。中途出现空洞要立刻 resync 并停止，
    // 否则客户端会拿着一个"看起来连续"的游标继续跑。
    let mut cursor_now = plan.next_cursor().unwrap_or(0);
    let deadline = std::time::Instant::now() + Duration::from_millis(max_ms);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(heartbeat_ms));
        let head = feed.head();
        if head > cursor_now {
            let events = feed.read_from(cursor_now + 1, DEFAULT_BACKLOG_LIMIT);
            let continuous = events
                .first()
                .map(|event| event.sequence == cursor_now + 1)
                .unwrap_or(false);
            if !continuous {
                let frame = StreamFrame::Resync {
                    reason: "跟随期间增量出现空洞",
                    retry_ms: DEFAULT_RETRY_MS,
                };
                let _ = write_frame(&mut stream, &frame);
                stats.record_frame(&frame);
                return Ok(());
            }
            for event in events {
                let frame = StreamFrame::Event(event);
                if write_frame(&mut stream, &frame).is_err() {
                    return Ok(());
                }
                stats.record_frame(&frame);
            }
            cursor_now = stats.last_cursor.unwrap_or(cursor_now);
            continue;
        }
        if write_frame(&mut stream, &StreamFrame::Heartbeat).is_err() {
            return Ok(());
        }
        stats.record_frame(&StreamFrame::Heartbeat);
    }
    Ok(())
}

/// 写 SSE 响应头：没有 `Content-Length`，也不复用连接。
fn begin_stream(stream: &mut TcpStream) -> Result<(), HostError> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        crate::event_stream::SSE_CONTENT_TYPE
    );
    stream
        .write_all(head.as_bytes())
        .map_err(|err| HostError::Io(err.to_string()))?;
    stream.flush().map_err(|err| HostError::Io(err.to_string()))
}

fn write_frame(
    stream: &mut TcpStream,
    frame: &crate::event_stream::StreamFrame,
) -> Result<(), HostError> {
    stream
        .write_all(frame.encode().as_bytes())
        .map_err(|err| HostError::Io(err.to_string()))?;
    stream.flush().map_err(|err| HostError::Io(err.to_string()))
}

fn read_request(stream: &mut TcpStream) -> Result<Request, HostError> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    // 头部上限 16 KiB：控制面请求只该有几十字节。
    while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream
            .read(&mut chunk)
            .map_err(|err| HostError::Protocol(err.to_string()))?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > 16 * 1024 {
            return Err(HostError::Protocol("请求头超过 16 KiB".to_string()));
        }
    }
    let head_end = buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| HostError::Protocol("缺少请求头结束标记".to_string()))?;
    let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut request_line = lines
        .next()
        .ok_or_else(|| HostError::Protocol("缺少请求行".to_string()))?
        .split_whitespace();
    let method = request_line.next().unwrap_or_default().to_string();
    let path = request_line.next().unwrap_or_default().to_string();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.push((key.trim().to_string(), value.trim().to_string()));
        }
    }

    let mut request = Request {
        method,
        path,
        headers,
        body: String::new(),
        body_bytes: Vec::new(),
    };
    let length: usize = request
        .header("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < length {
        let read = stream
            .read(&mut chunk)
            .map_err(|err| HostError::Protocol(err.to_string()))?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    request.body_bytes = body[..body.len().min(length)].to_vec();
    request.body = String::from_utf8_lossy(&request.body_bytes).to_string();
    Ok(request)
}

/// 用 DTO 写响应。
///
/// 序列化失败按 500 处理：DTO 写错是服务端缺陷，不能冒充请求错误；
/// 且这条路径上不能 panic——`run` 只捕获 `Err`，panic 会带走整个宿主。
fn respond_dto<T: serde::Serialize>(
    stream: &mut TcpStream,
    status: u16,
    body: &T,
    cors: Option<&str>,
) -> Result<(), HostError> {
    match serde_json::to_string(body) {
        Ok(text) => respond(stream, status, &text, cors),
        Err(_) => respond(stream, 500, r#"{"error":"BOD_ENCODE_FAILED"}"#, cors),
    }
}

/// CORS 响应头。只有通过白名单校验的来源才拿得到，且只回显它自己。
///
/// `Vary: Origin` 与回显同生同灭：没有 Origin 的响应没有按来源分叉，不该声称分叉了。
fn cors_headers(cors: Option<&str>) -> String {
    match cors {
        Some(origin) => format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n"),
        None => String::new(),
    }
}

/// 预检响应：不读业务、不写业务，只回答「这个方法与这些头能不能用」。
///
/// 允许头里必须有 `Authorization`：产品接口一律 `Auth::Bearer`，页面调它就要带会话密钥。
/// 不带 `Access-Control-Allow-Credentials`：主体由宿主装配决定，不靠 cookie，
/// 打开凭据反而会把 `SameSite` 与跨源读权限绑在一起，平白多一层可变项。
fn respond_preflight(stream: &mut TcpStream, cors: Option<&str>) -> Result<(), HostError> {
    let response = format!(
        "HTTP/1.1 204 No Content\r\n{}\
Access-Control-Allow-Methods: GET, POST, PUT, PATCH, DELETE, OPTIONS\r\n\
Access-Control-Allow-Headers: Content-Type, Authorization\r\n\
Access-Control-Max-Age: 600\r\n\
Content-Length: 0\r\nConnection: close\r\n\r\n",
        cors_headers(cors)
    );
    stream
        .write_all(response.as_bytes())
        .map_err(|err| HostError::Io(err.to_string()))?;
    let _ = stream.flush();
    Ok(())
}

fn respond(
    stream: &mut TcpStream,
    status: u16,
    body: &str,
    cors: Option<&str>,
) -> Result<(), HostError> {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        501 => "Not Implemented",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        cors_headers(cors),
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .map_err(|err| HostError::Io(err.to_string()))?;
    let _ = stream.flush();
    Ok(())
}

fn respond_bytes(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    headers: &[(&str, String)],
    body: &[u8],
    cors: Option<&str>,
) -> Result<(), HostError> {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let extra: String = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n{extra}{}Content-Length: {}\r\nConnection: close\r\n\r\n",
        cors_headers(cors),
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .map_err(|err| HostError::Io(err.to_string()))?;
    stream
        .write_all(body)
        .map_err(|err| HostError::Io(err.to_string()))?;
    let _ = stream.flush();
    Ok(())
}

/// 发一个请求并读回状态码与响应头/体。
///
/// `pub(crate)`：CLI 侧的宿主客户端（`host_client`）要用同一套连接与超时语义。
/// 另起一份实现会让「探活成功但请求超时」这类现象在两处给出不同答案。
pub(crate) fn roundtrip(
    address: &str,
    timeout: Duration,
    request: &str,
) -> Result<(u16, String), HostError> {
    let socket: SocketAddr = address
        .parse()
        .map_err(|err| HostError::Unreachable(format!("{address}: {err}")))?;
    let mut stream = TcpStream::connect_timeout(&socket, timeout)
        .map_err(|err| HostError::Unreachable(format!("{address}: {err}")))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    stream
        .write_all(request.as_bytes())
        .map_err(|err| HostError::Io(err.to_string()))?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|err| HostError::Io(err.to_string()))?;
    let status = response
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| HostError::Protocol("缺少状态行".to_string()))?;
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    Ok((status, body))
}

fn post_json(
    address: &str,
    path: &str,
    body: &str,
    bearer: Option<&str>,
    timeout: Duration,
) -> Result<(u16, String), HostError> {
    let mut request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(token) = bearer {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    roundtrip(address, timeout, &request)
}

/// 客户端探测：读描述 → 确认协议一致 → 握手换会话密钥。
pub fn probe(descriptor_path: &Path, timeout: Duration) -> Result<AttachedHost, HostError> {
    let descriptor = read_descriptor(descriptor_path)?;
    let (status, body) = roundtrip(
        &descriptor.address,
        timeout,
        &format!(
            "GET /_bod/health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            descriptor.address
        ),
    )?;
    if status != 200 {
        return Err(HostError::Unreachable(format!(
            "健康检查返回 {status}（描述可能已过期）"
        )));
    }
    let health: serde_json::Value =
        serde_json::from_str(&body).map_err(|err| HostError::Protocol(err.to_string()))?;
    if health.get("instance_id").and_then(|value| value.as_str())
        != Some(descriptor.instance_id.as_str())
    {
        return Err(HostError::Descriptor(
            "描述文件的实例与监听者不一致（地址已被他人复用）".to_string(),
        ));
    }

    let payload = serde_json::json!({ "handshake_token": descriptor.handshake_token });
    let (status, body) = post_json(
        &descriptor.address,
        "/_bod/handshake",
        &payload.to_string(),
        None,
        timeout,
    )?;
    match status {
        200 => {
            let reply: serde_json::Value =
                serde_json::from_str(&body).map_err(|err| HostError::Protocol(err.to_string()))?;
            let session_key = reply
                .get("session_key")
                .and_then(|value| value.as_str())
                .ok_or_else(|| HostError::Protocol("握手响应缺少 session_key".to_string()))?
                .to_string();
            Ok(AttachedHost {
                descriptor,
                session_key,
            })
        }
        401 => Err(HostError::Denied),
        other => Err(HostError::Protocol(format!("握手返回 {other}"))),
    }
}

/// 请求宿主停止；只应在 `close_action=stop_host` 且宿主由本次启动时调用。
pub fn request_shutdown(
    address: &str,
    session_key: &str,
    timeout: Duration,
) -> Result<(), HostError> {
    let (status, _) = post_json(address, "/_bod/shutdown", "{}", Some(session_key), timeout)?;
    match status {
        200 => Ok(()),
        401 => Err(HostError::Denied),
        other => Err(HostError::Protocol(format!("停止返回 {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn correlation_ids_are_unique_and_carry_instance_prefix() {
        let first = next_correlation_id("inst-0123456789abcdef");
        let second = next_correlation_id("inst-0123456789abcdef");
        assert!(first.starts_with("req-01234567-"), "{first}");
        assert_ne!(first, second, "同进程内序号必须递增，不能重复");
        let a: u64 = first.rsplit('-').next().unwrap().parse().unwrap();
        let b: u64 = second.rsplit('-').next().unwrap().parse().unwrap();
        assert_eq!(b, a + 1, "序号应严格 +1");
    }

    #[test]
    fn correlation_id_tolerates_non_ascii_instance_id() {
        // 正常路径的实例 ID 是 hex，但这里不该有 panic 的可能：它在日志路径上。
        let id = next_correlation_id("实例-未预期");
        assert!(id.starts_with("req-"), "{id}");
    }

    #[test]
    fn json_status_maps_to_two_outcomes_only() {
        assert_eq!(outcome_for_json_status(200), RequestOutcome::Allowed);
        assert_eq!(outcome_for_json_status(204), RequestOutcome::Allowed);
        assert_eq!(outcome_for_json_status(299), RequestOutcome::Allowed);
        assert_eq!(outcome_for_json_status(199), RequestOutcome::Failed);
        assert_eq!(outcome_for_json_status(300), RequestOutcome::Failed);
        assert_eq!(outcome_for_json_status(500), RequestOutcome::Failed);
    }

    #[test]
    fn request_outcome_labels_are_stable() {
        // 这些字符串进日志与指标，改了等于改观测口径。
        for (outcome, label) in [
            (RequestOutcome::Allowed, "allowed"),
            (RequestOutcome::Upgraded, "upgraded"),
            (RequestOutcome::DeniedAuth, "denied_auth"),
            (RequestOutcome::RejectedHost, "rejected_host"),
            (RequestOutcome::ReadOnly, "read_only"),
            (RequestOutcome::Failed, "failed"),
            (RequestOutcome::NotFound, "not_found"),
        ] {
            assert_eq!(outcome.as_str(), label);
        }
    }

    fn temp_descriptor(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "bod-host-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(DESCRIPTOR_FILE)
    }

    /// 起一个真实宿主线程；返回地址、描述路径与停止句柄。
    fn start_host(tag: &str) -> (PathBuf, String, AttachedHost) {
        let path = temp_descriptor(tag);
        let server = HostServer::bind("127.0.0.1:0", &path, 1_763_500_000_000).unwrap();
        let address = server.address();
        let instance = server.instance_id_for_test();
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let _ = server.run();
        });
        ready_rx.recv().unwrap();
        let attached = probe(&path, Duration::from_secs(2)).unwrap();
        assert_eq!(attached.descriptor.instance_id, instance);
        (path, address, attached)
    }

    fn start_host_with_gauge(
        tag: &str,
    ) -> (
        PathBuf,
        String,
        AttachedHost,
        crate::event_stream::SubscriberGauge,
    ) {
        let path = temp_descriptor(tag);
        let server = HostServer::bind("127.0.0.1:0", &path, 1_763_500_000_000).unwrap();
        let address = server.address();
        let instance = server.instance_id_for_test();
        assert_eq!(server.live_sse_subscribers(), 0);
        let gauge = server.sse_subscribers();
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let _ = server.run();
        });
        ready_rx.recv().unwrap();
        let attached = probe(&path, Duration::from_secs(2)).unwrap();
        assert_eq!(attached.descriptor.instance_id, instance);
        (path, address, attached, gauge)
    }

    fn open_follow(address: &str, session_key: &str) -> TcpStream {
        let socket: SocketAddr = address.parse().expect("地址");
        let mut stream =
            TcpStream::connect_timeout(&socket, Duration::from_secs(2)).expect("连接宿主");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let request = format!(
            "GET /_bod/events?follow=1&max_ms=30000&heartbeat_ms=50 HTTP/1.1\r\n\
             Host: {address}\r\n\
             Authorization: Bearer {session_key}\r\n\
             Connection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).expect("写订阅请求");
        let mut buf = Vec::new();
        let mut chunk = [0u8; 512];
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                        let text = String::from_utf8_lossy(&buf);
                        assert!(
                            text.starts_with("HTTP/1.1 200"),
                            "跟随订阅必须是 SSE 200：{text}"
                        );
                        return stream;
                    }
                }
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        || err.kind() == std::io::ErrorKind::TimedOut =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("读 SSE 头失败：{err}"),
            }
        }
        panic!("未读到 SSE 响应头：{}", String::from_utf8_lossy(&buf));
    }

    fn wait_live(gauge: &crate::event_stream::SubscriberGauge, expected: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if gauge.live() == expected {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("并发订阅数未到 {expected}，实际 {}", gauge.live());
    }

    impl HostServer {
        fn instance_id_for_test(&self) -> String {
            self.descriptor.instance_id.clone()
        }
    }

    #[test]
    fn descriptor_is_written_without_secret_in_summary() {
        let path = temp_descriptor("descriptor");
        let server = HostServer::bind("127.0.0.1:0", &path, 1_763_500_000_000).unwrap();
        let descriptor = read_descriptor(&path).unwrap();
        assert_eq!(descriptor.protocol, PROTOCOL);
        assert_eq!(descriptor.address, server.address());
        assert_eq!(descriptor.pid, std::process::id());
        assert!(!descriptor.handshake_token.is_empty());
        // 可公开摘要里不能出现令牌。
        assert!(
            !descriptor
                .public_summary()
                .contains(&descriptor.handshake_token)
        );
        let _ = std::fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn descriptor_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_descriptor("perm");
        let _server = HostServer::bind("127.0.0.1:0", &path, 1_763_500_000_000).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "描述文件含握手令牌，必须 0600");
    }

    #[test]
    fn probe_returns_session_key_and_rejects_wrong_token() {
        let (path, _address, attached) = start_host("probe");
        assert!(!attached.session_key.is_empty());

        let descriptor = read_descriptor(&path).unwrap();
        let (status, _) = post_json(
            &descriptor.address,
            "/_bod/handshake",
            &serde_json::json!({ "handshake_token": "wrong" }).to_string(),
            None,
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(status, 401);

        // 收尾：带正确会话密钥停止宿主。
        request_shutdown(
            &attached.descriptor.address,
            &attached.session_key,
            Duration::from_secs(2),
        )
        .unwrap();
    }

    #[test]
    fn shutdown_requires_session_key() {
        let (_path, address, attached) = start_host("shutdown");
        let (status, _) = post_json(
            &address,
            "/_bod/shutdown",
            "{}",
            Some("not-the-key"),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(status, 401);
        request_shutdown(&address, &attached.session_key, Duration::from_secs(2)).unwrap();
    }

    /// §11 冻结的路径必须真的可路由：先过会话关；未装配写端口回 401，不是 501。
    ///
    /// 这条测的是**分发**，不是契约：如果前缀分流写错，请求会落到控制面表上，
    /// 结果是 404——客户端会把「契约冻结了」理解成「路径拼错了」。
    #[test]
    fn frozen_product_paths_are_routed_and_unassembled_writes_are_denied() {
        let (_path, address, attached) = start_host("product-stub");
        let body = r#"{"project_id":"p1"}"#;

        let (denied, _) = post_json(
            &address,
            "/api/v1/delivery-tracking/imports",
            body,
            None,
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(denied, 401, "没有会话密钥时必须拒绝，而不是泄露实现细节");

        for path in [
            "/api/v1/workbench/assignments",
            "/api/v1/workbench/decisions",
            "/api/v1/workbench/deliverables",
        ] {
            let (status, response) = roundtrip(
                &address,
                Duration::from_secs(2),
                &format!(
                    "GET {path} HTTP/1.1\r\nHost: {address}\r\n\
                     Authorization: Bearer {}\r\nConnection: close\r\n\r\n",
                    attached.session_key
                ),
            )
            .unwrap();
            assert_eq!(status, 401, "{path} {response}");
            assert!(
                response.contains("BOD_API_DENIED"),
                "未装配列表必须 401：{path} {response}"
            );
            assert!(
                !response.contains("BOD_NOT_IMPLEMENTED"),
                "served 列表不得再回 501：{path} {response}"
            );
            assert!(
                !response.contains("BOD_NOT_FOUND"),
                "工作台 GET 必须走产品路由表：{path} {response}"
            );
        }

        for path in [
            "/api/v1/workbench/assignments",
            "/api/v1/workbench/decisions/d-1",
            "/api/v1/delivery-tracking/imports",
            "/api/v1/delivery-tracking/t-1/links",
            "/api/v1/delivery-observations",
            "/api/v1/feedback-receipts/t-1/drafts",
            "/api/v1/feedback-receipts/t-1/drafts/d-1/send",
            "/api/v1/delivery-send-intents/si-1/dispatch",
            "/api/v1/delivery-tracking/t-1/corrections",
        ] {
            let (status, response) = post_json(
                &address,
                path,
                body,
                Some(&attached.session_key),
                Duration::from_secs(2),
            )
            .unwrap();
            assert_eq!(status, 401, "{path} {response}");
            assert!(
                response.contains("BOD_API_DENIED"),
                "未装配写端口必须与 GET 同答 401：{path} {response}"
            );
            assert!(
                !response.contains("BOD_NOT_IMPLEMENTED"),
                "served 写操作不得再回 501：{path} {response}"
            );
            assert!(
                !response.contains("BOD_NOT_FOUND"),
                "新 POST 必须走产品路由表，不能落到控制面 404：{path} {response}"
            );
        }

        // 静态段优先于参数段：`imports` 不能被 `/delivery-tracking/{id}` 吃掉。
        // 用 GET 验证方法不符（GET 只在 {id} 上注册），对外仍答 404。
        let (wrong_method, response) = roundtrip(
            &address,
            Duration::from_secs(2),
            &format!(
                "GET /api/v1/delivery-tracking/imports HTTP/1.1\r\nHost: {address}\r\n\
                 Authorization: Bearer {}\r\nConnection: close\r\n\r\n",
                attached.session_key
            ),
        )
        .unwrap();
        assert_eq!(wrong_method, 404, "{response}");
        assert!(
            response.contains("BOD_NOT_FOUND"),
            "方法不符对外仍是 404，不得回一段跟踪项：{response}"
        );
        assert!(
            !response.contains("\"tracking_id\""),
            "GET imports 不得被解析成 id=imports 的跟踪项：{response}"
        );

        request_shutdown(&address, &attached.session_key, Duration::from_secs(2)).unwrap();
    }

    /// 3.7：Host/Origin 在路由之前。没有 Origin 不等于跳过 Host 白名单；
    /// `null` Origin 一律拒。
    #[test]
    fn product_writes_without_origin_still_reject_unlisted_hosts() {
        let (_path, address, attached) = start_host("host-origin-write");
        let body = "{}";
        let path = "/api/v1/delivery-tracking/imports";

        let (status, response) = roundtrip(
            &address,
            Duration::from_secs(2),
            &format!(
                "POST {path} HTTP/1.1\r\nHost: evil.example:1\r\n\
                 Authorization: Bearer {}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                attached.session_key,
                body.len()
            ),
        )
        .unwrap();
        assert_eq!(status, 403, "{response}");
        assert!(
            response.contains("BOD_HOST_NOT_ALLOWED"),
            "无 Origin 的非白名单 Host 必须仍拒：{response}"
        );

        let (status, response) = roundtrip(
            &address,
            Duration::from_secs(2),
            &format!(
                "POST {path} HTTP/1.1\r\nHost: {address}\r\nOrigin: null\r\n\
                 Authorization: Bearer {}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                attached.session_key,
                body.len()
            ),
        )
        .unwrap();
        assert_eq!(status, 403, "{response}");
        assert!(
            response.contains("BOD_ORIGIN_NOT_ALLOWED"),
            "null Origin 必须拒：{response}"
        );

        let (status, response) = post_json(
            &address,
            path,
            body,
            Some(&attached.session_key),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(status, 401, "{response}");
        assert!(
            response.contains("BOD_API_DENIED"),
            "合法 Host、无 Origin 应过校验再走装配：{response}"
        );

        request_shutdown(&address, &attached.session_key, Duration::from_secs(2)).unwrap();
    }

    /// 读完整响应文本（含响应头）。`roundtrip` 只回 body，断言 CORS 头需要这一份。
    fn full_response(address: &str, request: &str) -> String {
        use std::io::{Read, Write};
        let socket: std::net::SocketAddr = address.parse().expect("地址合法");
        let mut stream = std::net::TcpStream::connect_timeout(&socket, Duration::from_secs(2))
            .expect("应能连上测试宿主");
        stream.write_all(request.as_bytes()).expect("请求应写得出");
        let mut text = String::new();
        stream.read_to_string(&mut text).expect("应读得到响应");
        text
    }

    /// 6.3：WebView 的预检必须在不进路由的情况下答完，且只对本应用来源回显。
    #[test]
    fn preflight_is_answered_before_routing() {
        let (_path, address, attached) = start_host("cors-preflight");
        let response = full_response(
            &address,
            &format!(
                "OPTIONS /api/v1/does-not-exist HTTP/1.1\r\nHost: {address}\r\n\
                 Origin: http://tauri.localhost\r\n\
                 Access-Control-Request-Method: POST\r\n\
                 Access-Control-Request-Headers: content-type\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(
            response.starts_with("HTTP/1.1 204"),
            "预检应是 204 而不是路由的 404：{response}"
        );
        assert!(
            response.contains("Access-Control-Allow-Origin: http://tauri.localhost"),
            "应精确回显请求的来源：{response}"
        );
        assert!(
            response.contains("Vary: Origin"),
            "按来源分叉的响应必须声明 Vary：{response}"
        );
        assert!(
            response
                .contains("Access-Control-Allow-Methods: GET, POST, PUT, PATCH, DELETE, OPTIONS"),
            "允许的方法要写全，否则写请求过不了预检：{response}"
        );
        assert!(
            response.contains("Access-Control-Allow-Headers: Content-Type, Authorization"),
            "JSON 写请求带 Content-Type、产品接口要 Bearer，预检要放行这两个头：{response}"
        );
        assert!(
            !response.contains("Access-Control-Allow-Credentials"),
            "主体由宿主装配决定，不靠 cookie，不得打开凭据：{response}"
        );
        assert!(
            !response.contains("Access-Control-Allow-Origin: *"),
            "通配回显等于对任何网页开放本机控制面：{response}"
        );

        // 预检不得顺手停服：能接着做健康检查就说明控制面还活着。
        let (status, _) = roundtrip(
            &address,
            Duration::from_secs(2),
            &format!("GET /_bod/health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"),
        )
        .unwrap();
        assert_eq!(status, 200);

        request_shutdown(&address, &attached.session_key, Duration::from_secs(2)).unwrap();
    }

    /// 非白名单来源连预检都过不去，且响应里没有任何 CORS 头可读。
    #[test]
    fn preflight_from_an_unlisted_origin_is_rejected_without_cors() {
        let (_path, address, attached) = start_host("cors-foreign");
        let response = full_response(
            &address,
            &format!(
                "OPTIONS /api/v1/workbench/assignments HTTP/1.1\r\nHost: {address}\r\n\
                 Origin: https://evil.example\r\n\
                 Access-Control-Request-Method: POST\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(
            response.starts_with("HTTP/1.1 403"),
            "外部来源的预检必须拒：{response}"
        );
        assert!(
            response.contains("BOD_ORIGIN_NOT_ALLOWED"),
            "拒绝原因要稳定可判：{response}"
        );
        assert!(
            !response.contains("Access-Control-Allow-Origin"),
            "拒都拒了，不能给回显：{response}"
        );

        request_shutdown(&address, &attached.session_key, Duration::from_secs(2)).unwrap();
    }

    /// 普通响应：白名单来源拿到回显，无 Origin 的 CLI 请求一个头都不多。
    #[test]
    fn product_response_echoes_only_the_listed_origin() {
        let (_path, address, attached) = start_host("cors-echo");

        let with_origin = full_response(
            &address,
            &format!(
                "GET /_bod/health HTTP/1.1\r\nHost: {address}\r\n\
                 Origin: http://tauri.localhost\r\nConnection: close\r\n\r\n"
            ),
        );
        assert!(with_origin.starts_with("HTTP/1.1 200"), "{with_origin}");
        assert!(
            with_origin.contains("Access-Control-Allow-Origin: http://tauri.localhost"),
            "白名单来源应能读到响应：{with_origin}"
        );
        assert!(with_origin.contains("Vary: Origin"), "{with_origin}");

        let without_origin = full_response(
            &address,
            &format!("GET /_bod/health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"),
        );
        assert!(
            without_origin.starts_with("HTTP/1.1 200"),
            "{without_origin}"
        );
        assert!(
            !without_origin.contains("Access-Control-Allow-Origin"),
            "CLI 不需要 CORS，加了会让「谁被允许跨源读」难以从响应看出来：{without_origin}"
        );

        request_shutdown(&address, &attached.session_key, Duration::from_secs(2)).unwrap();
    }

    /// 3.7：加产品 POST 只改路由表。`handle` 按前缀分流，不得出现具体路径。
    #[test]
    fn handle_does_not_branch_on_product_paths() {
        let src = include_str!("host_handshake.rs");
        let start = src.find("fn handle_with(").expect("handle 应存在");
        let rest = &src[start..];
        let end = rest
            .find("\n/// 请求结局")
            .expect("handle 之后应是请求结局注释");
        let handle = &rest[..end];
        for needle in [
            "/delivery-tracking/",
            "/delivery-observations",
            "/feedback-receipts/",
            "/delivery-send-intents/",
            "/workbench/",
        ] {
            assert!(
                !handle.contains(needle),
                "handle 不得按产品路径分支（出现 {needle}）。新 POST 只能进 delivery_api::ROUTES"
            );
        }
    }

    #[test]
    fn replica_rejects_product_writes_and_keeps_control_plane() {
        let path = temp_descriptor("replica-writes");
        let store = crate::store::SqliteStore::in_memory(&crate::config::BodConfig::default())
            .expect("内存库");
        let actor = crate::delivery_api::DeliveryActor {
            company_id: "company-default".to_string(),
            principal: crate::authorization::Principal {
                id: crate::domain::DomainId::new("replica-user"),
                kind: crate::authorization::PrincipalKind::User,
                claimed_roles: Vec::new(),
            },
        };
        let server = HostServer::bind("127.0.0.1:0", &path, 1_763_500_000_000)
            .unwrap()
            .with_readonly_delivery(
                std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store)),
                actor,
            );
        assert!(!server.accepts_product_writes(), "只读副本不得受理产品写入");
        let address = server.address();
        let instance = server.instance_id_for_test();
        let (ready_tx, ready_rx) = mpsc::channel();
        std::thread::spawn(move || {
            ready_tx.send(()).unwrap();
            let _ = server.run();
        });
        ready_rx.recv().unwrap();
        let attached = probe(&path, Duration::from_secs(2)).unwrap();
        assert_eq!(attached.descriptor.instance_id, instance);

        let (status, response) = post_json(
            &address,
            "/api/v1/delivery-tracking/imports",
            r#"{"project_id":"p1"}"#,
            Some(&attached.session_key),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(status, 403, "{response}");
        assert!(
            response.contains(PRODUCT_WRITE_DENIED),
            "只读副本的产品 POST 必须是稳定码：{response}"
        );
        assert!(
            !response.contains("BOD_NOT_IMPLEMENTED"),
            "不得落到 planned 的 501：{response}"
        );

        let (health, _) = roundtrip(
            &address,
            Duration::from_secs(2),
            &format!("GET /_bod/health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"),
        )
        .unwrap();
        assert_eq!(health, 200, "只读不得关掉控制面");

        request_shutdown(&address, &attached.session_key, Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn live_sse_subscribers_tracks_follow_connections() {
        let (_path, address, attached, gauge) = start_host_with_gauge("sse-count");
        assert_eq!(gauge.live(), 0);
        assert!(!gauge.exceeds_async_review_threshold());

        let (status, _) = roundtrip(
            &address,
            Duration::from_secs(2),
            &format!(
                "GET /_bod/events?follow=1 HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
            ),
        )
        .unwrap();
        assert_eq!(status, 401, "缺密钥不得算作订阅");
        assert_eq!(gauge.live(), 0, "401 不得进入条件 A 的计数");

        let first = open_follow(&address, &attached.session_key);
        wait_live(&gauge, 1);
        let second = open_follow(&address, &attached.session_key);
        wait_live(&gauge, 2);
        assert!(
            !gauge.exceeds_async_review_threshold(),
            "两路跟随远低于阈值 50"
        );

        drop(first);
        wait_live(&gauge, 1);
        drop(second);
        wait_live(&gauge, 0);

        request_shutdown(&address, &attached.session_key, Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn health_never_returns_secret_material() {
        let (_path, address, attached) = start_host("health");
        let (status, body) = roundtrip(
            &address,
            Duration::from_secs(2),
            &format!("GET /_bod/health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"),
        )
        .unwrap();
        assert_eq!(status, 200);
        assert!(!body.contains(&attached.session_key));
        assert!(!body.contains(&attached.descriptor.handshake_token));
        assert!(body.contains(&attached.descriptor.instance_id));
        request_shutdown(&address, &attached.session_key, Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn stale_descriptor_reports_unreachable_instead_of_hanging() {
        let path = temp_descriptor("stale");
        // 端口从未监听：必须快速失败，而不是让桌面卡住。
        let descriptor = HostDescriptor {
            protocol: PROTOCOL.to_string(),
            address: "127.0.0.1:9".to_string(),
            pid: 1,
            instance_id: "inst-stale".to_string(),
            handshake_token: "token".to_string(),
            written_at_ms: 0,
        };
        write_descriptor(&path, &descriptor).unwrap();
        let error = probe(&path, Duration::from_millis(300)).unwrap_err();
        assert!(matches!(error, HostError::Unreachable(_)));
    }

    #[test]
    fn descriptor_with_unknown_field_is_rejected() {
        let path = temp_descriptor("unknown");
        std::fs::write(
            &path,
            r#"{"protocol":"bod-host/v1","address":"127.0.0.1:1","pid":1,
                "instance_id":"x","handshake_token":"t","written_at_ms":0,"extra":1}"#,
        )
        .unwrap();
        let error = read_descriptor(&path).unwrap_err();
        assert!(matches!(error, HostError::Descriptor(_)));
    }
    #[test]
    fn node_listener_has_its_own_policy_and_only_node_routes() {
        use crate::node_gateway::{NodeGateway, random_token};

        let path = temp_descriptor("node-listener");
        let store =
            crate::store::SqliteStore::in_memory(&crate::config::BodConfig::default()).unwrap();
        let port = std::sync::Arc::new(crate::store::read_port::StoreTrackingRead::new(store));
        let gateway = std::sync::Arc::new(crate::store::node_gateway::StoreNodeGateway::new(
            port, None,
        ));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let code = gateway.mint_pairing_code(600_000, 5, now).unwrap()["code"]
            .as_str()
            .unwrap()
            .to_string();
        let mut server = HostServer::bind("127.0.0.1:0", &path, 1_000).unwrap();
        let control = server.address();
        let instance = server.instance_id_for_test();
        server = server
            .with_node_gateway(gateway, "https://example.invalid")
            .bind_node_listener("127.0.0.1:0")
            .unwrap();
        let node = server.node_address().unwrap().to_string();
        std::thread::spawn(move || {
            let _ = server.run();
        });
        let attached = probe(&path, Duration::from_secs(2)).unwrap();
        assert_eq!(attached.descriptor.instance_id, instance);

        // 节点端口不暴露控制面路由。
        let (status, _) = roundtrip(
            &node,
            Duration::from_secs(2),
            &format!("GET /_bod/health HTTP/1.1\r\nHost: {node}\r\nConnection: close\r\n\r\n"),
        )
        .unwrap();
        assert_eq!(status, 404);

        // 浏览器 Origin 不在节点策略里，必须在进路由前被拒。
        let (status, body) = post_json(
            &node,
            "/_bod/node/pairing",
            &format!(
                r#"{{"message":"PairingRequest","request_id":"pair-http","node_id":"node-http","node_version":"0.1.0","protocol_version":"bod-execution/v1","contract_revision":1,"platform":{{"os":"linux","arch":"x86_64"}},"key_id":"node-key-http","public_key":"ed25519:{}","pairing_code":"{code}"}}"#,
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
            ),
            None,
            Duration::from_secs(2),
        )
        .unwrap();
        // 没有 Origin，Host 命中节点策略，进入 handler；配对码有效则返回 pending。
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("PairingStatus"), "{body}");

        let (status, _) = post_json(
            &control,
            "/_bod/node/pairings/pair-http/approve",
            r#"{"project_ids":["proj-http"],"role":"executor"}"#,
            Some(&attached.session_key),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(status, 200);

        let (status, body) = roundtrip(
            &node,
            Duration::from_secs(2),
            &format!(
                "GET /_bod/node/pairing/pair-http HTTP/1.1\r\nHost: {node}\r\nAuthorization: Bearer {code}\r\nConnection: close\r\n\r\n"
            ),
        )
        .unwrap();
        assert_eq!(status, 200);
        assert!(body.contains("\"state\":\"approved\""), "{body}");
        assert!(body.contains("boddev_"), "{body}");

        request_shutdown(&control, &attached.session_key, Duration::from_secs(2)).unwrap();
        let _ = random_token("x");
    }
}
