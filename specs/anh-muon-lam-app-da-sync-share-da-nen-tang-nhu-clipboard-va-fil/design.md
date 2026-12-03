# Design: Anh muốn làm app đa sync share đa nền tảng như clipboard và file local như ai…

## Overview

**AutoSync** — app đồng bộ clipboard và gửi file giữa các máy của anh (giống AirDrop), chạy trên **macOS, Linux, Windows, Android**, qua **mạng LAN** và **Tailscale**. Miễn phí, không giới hạn tính năng.

Vấn đề cần giải quyết so với LocalSend / CrossPaste:

- **"Không thấy thiết bị"**: 2 app kia chủ yếu dò máy bằng multicast. Multicast hay bị chặn (Wi‑Fi bật AP isolation, router lọc multicast, firewall Windows, khác VLAN/subnet) và **không chạy qua Tailscale**. → AutoSync dò máy bằng **5 cách chạy song song**, trong đó có cách không cần multicast (gọi thẳng địa chỉ đã biết, đọc danh sách máy từ Tailscale).
- **Bản free bị giới hạn** (CrossPaste): AutoSync không có giới hạn nào.

Phạm vi bản đầu (v1):

- Ghép đôi (pair) các máy một lần, sau đó tự nhận ra nhau.
- Đồng bộ clipboard **text và ảnh** giữa các máy đã ghép đôi; có lịch sử clipboard.
- Gửi file/thư mục (kéo thả hoặc nút Share trên Android), **gửi tiếp được khi bị đứt**, kiểm tra toàn vẹn.
- Hiển thị máy đang online và đang nối qua LAN hay Tailscale.

Ngoài phạm vi v1: iOS, relay server riêng (Tailscale đã lo phần khác mạng), sync file trong clipboard (copy file ở Explorer/Finder), gửi cho máy chưa ghép đôi.

Giới hạn nền tảng (không tránh được, LocalSend/CrossPaste cũng bị):

- **Android 10+ cấm app đọc clipboard khi chạy nền.** Trên Android: clipboard được đọc khi mở app, khi bấm nút "Gửi clipboard", hoặc qua menu Share / Quick Settings tile. Nhận clipboard từ máy khác vẫn tự động (ghi clipboard được phép khi có foreground service).
- Android chạy nền nhờ **foreground service** (có 1 thông báo thường trực) — tắt được trong Settings, khi đó chỉ nhận khi mở app.
- Linux Wayland: cần compositor hỗ trợ `wlr-data-control` / `ext-data-control` (KDE, Hyprland, Sway có; GNOME bản cũ không có → fallback đọc khi cửa sổ app được focus).

## Architecture

Công nghệ: **Tauri 2** — lõi viết bằng Rust (dùng chung mọi nền tảng), giao diện web (React + TypeScript + Vite).

```
┌──────────────────────── 1 thiết bị ────────────────────────┐
│  UI (React)  ──Tauri commands / events──┐                  │
│                                          ▼                  │
│  src-tauri (app shell: tray, autostart, Android service)    │
│                                          │                  │
│  crates/autosync-core (Rust, không phụ thuộc Tauri)         │
│   ├ identity   khóa + chứng chỉ TLS của máy                 │
│   ├ store      config.json, peers.json, history.sqlite      │
│   ├ discovery  5 cách dò máy ──► PeerRegistry               │
│   ├ server     HTTPS API (axum + rustls, mTLS)              │
│   ├ client     gọi HTTPS tới máy khác (ghim chứng chỉ)      │
│   ├ pairing    ghép đôi bằng mã 6 số                        │
│   ├ clipboard  theo dõi + ghi clipboard, chống vòng lặp     │
│   └ transfer   gửi/nhận file, resume, kiểm tra BLAKE3       │
└─────────────────────────────────────────────────────────────┘
          ▲  HTTPS (TLS 1.3, cả 2 chiều đều xác thực)  ▼
                 máy khác (qua LAN IP hoặc Tailscale 100.x)
```

Nguyên tắc chính:

- **Lõi tách khỏi Tauri** (`autosync-core`) → test được bằng `cargo test`, chạy 2 "máy" giả trong 1 tiến trình trên localhost.
- **Một cổng cố định** TCP `47820` (HTTPS) + UDP `47820` (broadcast). Nếu cổng bận, dùng cổng ngẫu nhiên và quảng bá cổng đó qua mDNS/broadcast/hello.
- **Mọi kết nối đều mã hóa** TLS 1.3. Mỗi máy có 1 chứng chỉ tự ký; khi ghép đôi, 2 máy lưu "dấu vân tay" (fingerprint) chứng chỉ của nhau. Sau đó chỉ tin đúng chứng chỉ đó (chống giả mạo trong LAN).
- **Chỉ máy đã ghép đôi** mới được gửi clipboard/file. Máy lạ chỉ gọi được `/hello` và `/pair/*`.
- **Cổng mở cho cả mạng**, nên mọi thứ máy lạ có thể bắt mình giữ đều có giới hạn: số kết nối (tổng và theo từng IP), kích thước body, số yêu cầu ghép đôi đang chờ, số máy lạ được nhớ, số lượt dò theo gói mDNS/broadcast.

### Dò thiết bị (phần quan trọng nhất)

5 nguồn chạy song song, cùng đổ vào `PeerRegistry`:

| # | Cách | Khi nào có tác dụng |
|---|------|---------------------|
| 1 | **mDNS** (`_autosync._tcp.local`) | LAN bình thường |
| 2 | **UDP broadcast** tới `255.255.255.255` và broadcast của từng subnet, mỗi 5s | Router chặn multicast nhưng không chặn broadcast |
| 3 | **Gọi thẳng địa chỉ đã biết** (unicast `GET /v1/hello`) tới mọi địa chỉ từng thấy của máy đã ghép đôi, mỗi 10s | Multicast + broadcast đều bị chặn, khác VLAN, qua Tailscale |
| 4 | **Tailscale**: desktop chạy `tailscale status --json`, lấy IP 100.x + MagicDNS của các máy online, gọi `/v1/hello` | Khác mạng, 4G, đi xa |
| 5 | **Nhập tay IP / quét QR** | Dự phòng cuối cùng |

Thêm 2 cơ chế để các nguồn trên mạnh hơn:

- **Trao đổi địa chỉ (gossip)**: mỗi lần `/hello`, 2 máy gửi nhau danh sách địa chỉ của mình (mọi IP LAN, IP Tailscale, tên MagicDNS). Nhờ vậy Android (không chạy được `tailscale` CLI) vẫn biết IP Tailscale của các máy khác — app Android tự đọc IP 100.x của chính nó từ network interface.
- **Chọn đường đi**: khi có nhiều địa chỉ, thử song song tất cả, lấy cái trả lời trước; ưu tiên LAN hơn Tailscale nếu cả 2 cùng sống (nhanh hơn). Máy bị coi là offline sau 3 lần hello liên tiếp thất bại (~30s).

Windows: installer thêm luật firewall cho TCP/UDP 47820 (lỗi "không thấy máy" phổ biến nhất trên Windows).

## Components and Interfaces

### Rust crate `crates/autosync-core`

```rust
// identity.rs
pub struct Identity { pub device_id: DeviceId, pub cert_der: Vec<u8>, key_der: Vec<u8> }
impl Identity {
    pub fn load_or_create(dir: &Path) -> Result<Identity>;
}
pub fn fingerprint(cert_der: &[u8]) -> DeviceId; // SHA-256 hex của chứng chỉ

// store.rs
pub struct Store { /* dir */ }
impl Store {
    pub fn open(dir: &Path) -> Result<Store>;
    pub fn config(&self) -> Config;              pub fn save_config(&self, c: &Config) -> Result<()>;
    pub fn peers(&self) -> Vec<PairedPeer>;      pub fn upsert_peer(&self, p: PairedPeer) -> Result<()>;
    pub fn remove_peer(&self, id: &DeviceId) -> Result<()>;
    pub fn add_history(&self, c: &ClipItem) -> Result<()>;   // giữ tối đa config.history_limit
    pub fn history(&self, limit: usize) -> Result<Vec<ClipItem>>;
}

// discovery/
pub trait DiscoverySource: Send + Sync {          // mdns, broadcast, known_peers, tailscale, manual
    fn name(&self) -> &'static str;
    async fn run(&self, tx: mpsc::Sender<Candidate>) -> Result<()>;
}
pub struct Candidate { pub addr: SocketAddr, pub via: Via, pub source: &'static str }
pub enum Via { Lan, Tailscale }                   // 100.64.0.0/10 hoặc fd7a:115c:a1e0::/48 → Tailscale
pub fn parse_tailscale_status(json: &str) -> Result<Vec<TailscalePeer>>;

// peers.rs
pub struct PeerRegistry { /* online state, addresses, best route */ }
impl PeerRegistry {
    pub fn on_hello(&self, from: SocketAddr, hello: Hello);
    pub fn on_probe_failed(&self, id: &DeviceId, addr: SocketAddr);
    pub fn best_addr(&self, id: &DeviceId) -> Option<SocketAddr>;
    pub fn snapshot(&self) -> Vec<PeerView>;
}

// node.rs — điểm vào duy nhất mà src-tauri dùng
pub struct Node { /* identity, store, registry, server, client, clipboard, transfers */ }
impl Node {
    pub async fn start(opts: NodeOptions) -> Result<Node>;  // opts: data_dir, port, clipboard backend, sources bật/tắt
    pub fn events(&self) -> broadcast::Receiver<Event>;
    pub fn peers(&self) -> Vec<PeerView>;
    pub async fn add_manual_address(&self, addr: &str) -> Result<PeerView>;
    pub async fn request_pair(&self, addr: SocketAddr) -> Result<PairSession>; // trả về mã 6 số
    pub fn confirm_pair(&self, session: PairId, confirmed: bool); // người dùng máy gửi yêu cầu đã so mã
    pub fn respond_pair(&self, session: PairId, accept: bool);    // người dùng máy nhận yêu cầu trả lời
    pub fn unpair(&self, id: &DeviceId) -> Result<()>;
    pub async fn send_clipboard_now(&self) -> Result<()>;
    pub fn copy_from_history(&self, clip: ClipId) -> Result<()>;
    pub async fn send_files(&self, to: &DeviceId, paths: Vec<PathBuf>) -> Result<TransferId>;
    pub fn respond_transfer(&self, id: TransferId, accept: bool);
    pub fn cancel_transfer(&self, id: TransferId);
    pub async fn shutdown(self);
}

pub enum Event {
    PeersChanged, PairRequest { session: PairId, peer: PeerInfo, code: String },
    PairResult { peer: DeviceId, ok: bool }, ClipReceived(ClipItem),
    TransferOffer(TransferView), TransferProgress(TransferView), TransferDone(TransferView),
}

// clipboard/
pub trait ClipboardBackend: Send + Sync {
    fn read(&self) -> Result<Option<ClipContent>>;
    fn write(&self, c: &ClipContent) -> Result<()>;
}
// desktop.rs: arboard (features: wayland-data-control, image-data), đọc mỗi 500ms
// memory.rs:  backend giả trong RAM cho test
// Android: implement trong src-tauri qua tauri-plugin-clipboard-manager
```

**Chống vòng lặp clipboard**: mỗi lần ghi clipboard do máy khác gửi tới, `clipboard` ghi lại hash BLAKE3 của nội dung; lần đọc tiếp theo nếu trùng hash đó thì bỏ qua (không gửi ngược lại). Mỗi `ClipItem` mang `origin` + `id`; máy nhận bỏ qua `id` đã thấy.

### HTTPS API (cổng 47820, mTLS — server biết fingerprint của bên gọi)

| Method & path | Ai được gọi | Mục đích |
|---|---|---|
| `GET /v1/hello` | mọi máy | Trả `Hello { device_id, name, platform, version, port, addresses[] }` |
| `POST /v1/pair/start` | mọi máy | Bắt đầu ghép đôi: gửi `hello`, nhận `{session, commitment}` (cam kết cho số ngẫu nhiên của máy nhận) |
| `POST /v1/pair/reveal` | mọi máy | Gửi số ngẫu nhiên của máy gọi, nhận số của máy nhận; cả 2 hiện mã 6 số |
| `POST /v1/pair/finish` | mọi máy | Máy gọi báo người dùng đã xác nhận (hoặc hủy); chờ người dùng máy nhận bấm Đồng ý (timeout 60s) |
| `POST /v1/clip` | đã ghép đôi | Gửi 1 `ClipItem` (JSON; ảnh mã hóa base64, tối đa `max_clip_bytes` của máy nhận; `origin` phải là máy gửi) |
| `POST /v1/transfers` | đã ghép đôi | Đề nghị gửi file: danh sách `{file_id, rel_path, size, blake3}`; trả `{accepted, offsets}` |
| `PUT /v1/transfers/{tid}/{fid}?offset=N` | đã ghép đôi | Stream nội dung file từ byte N |
| `GET /v1/transfers/{tid}/{fid}` | đã ghép đôi | Hỏi đã nhận bao nhiêu byte (để resume) |
| `DELETE /v1/transfers/{tid}` | đã ghép đôi | Hủy |

Máy chưa ghép đôi gọi endpoint "đã ghép đôi" → `403`. Fingerprint không khớp với cái đã lưu cho `device_id` đó → từ chối kết nối và báo cảnh báo trên UI.

### Ghép đôi (giống Bluetooth "so sánh mã số")

1. Máy A chọn máy B trong danh sách "Máy lạ gần đây" (hoặc nhập IP / quét QR).
2. A gọi `POST /v1/pair/start`. B sinh số ngẫu nhiên `n_B` và trả **cam kết** `SHA-256(fp_A ‖ fp_B ‖ n_B)` — chưa hiện gì.
3. A gọi `POST /v1/pair/reveal` kèm số ngẫu nhiên `n_A`. B trả `n_B` (A kiểm lại cam kết). Cả 2 hiển thị **cùng một mã 6 số** = 6 chữ số từ `SHA-256(fp_A ‖ fp_B ‖ n_A ‖ n_B)`. Mỗi phiên chỉ `reveal` được một lần.
4. Người dùng thấy mã khớp → bấm **xác nhận trên A** và **Đồng ý trên B**. A gọi `POST /v1/pair/finish`; B trả `accepted` khi người dùng B đã đồng ý. Chỉ khi **cả hai** đồng ý thì B lưu A và A lưu B. Hủy ở A (`confirmed: false`) làm hộp thoại ở B đóng lại.
- Vì sao cần số ngẫu nhiên + cam kết: fingerprint là công khai, nên mã chỉ tính từ fingerprint thì kẻ đứng giữa có thể thử hàng triệu chứng chỉ để hai màn hình ra cùng mã. B cam kết `n_B` trước khi biết `n_A` nên không bên nào lái được mã; kẻ đứng giữa (buộc phải dùng chứng chỉ khác với mỗi bên) nhận hai mã không liên quan, và mỗi lần thử lại là một hộp thoại mới hiện lên.
- Vì sao A cũng phải xác nhận: thứ trả lời ở địa chỉ A chọn có thể là máy khác mạo tên B và tự "đồng ý" ngay. Không có bước xác nhận ở A thì A sẽ tin máy đó.
- Câu trả lời `accepted` của B có thể mất trên đường về, khi B đã lưu A. Vì vậy B giữ câu trả lời thêm một lúc (thời hạn của mã + 30 giây) và A gọi lại `finish` khi không nhận được gì (tối đa 4 lần). Nếu A vẫn không nhận được, hoặc người dùng A hủy đúng lúc đó, A báo `confirmed: false` và B gỡ máy vừa lưu — không để một bên ghép đôi còn bên kia thì không.
- QR (desktop hiện, Android quét): chứa `addresses`, `port`, `fingerprint` → Android biết đúng chứng chỉ nên không cần dò máy và **không cần bấm xác nhận ở phía quét** (mã vẫn hiện để người dùng so trên desktop rồi bấm Đồng ý).
- Bản dùng giao thức `1` (AutoSync 0.1.0) không ghép đôi được với bản mới; máy đã ghép đôi từ trước vẫn đồng bộ bình thường.

### Gửi file

- Người gửi tính BLAKE3 từng file, gửi offer. Người nhận: nếu `auto_accept_from_paired` bật (mặc định bật) thì nhận luôn, không thì hiện hộp thoại.
- File ghi vào `<download_dir>/AutoSync/<rel_path>.part`, xong + kiểm BLAKE3 khớp mới đổi tên thành file thật. Trùng tên → thêm ` (1)`, ` (2)`.
- **Resume**: mất kết nối → người gửi tự thử lại (backoff 1s, 2s, 4s… tối đa 30s, trong 10 phút), hỏi `GET` offset rồi gửi tiếp từ đó. Có thể đổi đường (LAN → Tailscale) giữa chừng vì resume theo `transfer_id`, không theo kết nối.
- Thư mục: gửi như danh sách file với `rel_path` giữ cấu trúc.

### `src-tauri` (app shell)

- Tauri commands bọc các hàm `Node` (`list_peers`, `pair`, `respond_pair`, `send_files`, `history`, `get_config`, `set_config`, …); `Event` được emit sang UI.
- Desktop: icon ở khay hệ thống (tray), đóng cửa sổ = ẩn xuống tray; tự chạy khi đăng nhập (`tauri-plugin-autostart`); kéo thả file lên cửa sổ / lên tên máy để gửi.
- Android: foreground service (plugin Kotlin nhỏ) giữ server chạy nền; nhận Share intent (file, text, ảnh) → mở màn chọn máy; Quick Settings tile "Gửi clipboard".

### UI (`ui/`, React)

Màn hình: **Thiết bị** (danh sách máy đã ghép đôi + online/offline + nhãn LAN/Tailscale; máy lạ gần đây; nút Thêm bằng IP/QR), **Clipboard** (lịch sử, bấm để copy lại), **Truyền file** (đang gửi/nhận, tiến độ, hủy, mở thư mục), **Cài đặt** (tên máy, thư mục lưu, bật/tắt sync clipboard, tự nhận file, giới hạn lịch sử, chạy nền).

Bản vẽ chuẩn: `designs/anh-muon-lam-app-da-sync-share-da-nen-tang-nhu-clipboard-va-fil/index.html`. Phong cách:

- Giao diện tối (nền slate `#0b1120`), màu chính xanh `#3b82f6`, gradient thương hiệu xanh → tím; font Inter (đóng gói kèm app, không tải mạng); icon **lucide-react** (không dùng emoji).
- Màu nhãn cố định, luôn kèm icon/chữ (không chỉ dựa vào màu): LAN = xanh trời + icon Wi‑Fi, Tailscale = tím + icon quả địa cầu, Online = xanh lá, Đang chờ nối lại = vàng.
- Desktop: sidebar 4 mục + khu nội dung; màn Thiết bị có radar dò máy và vùng thả file; thẻ máy nhận kéo thả. Android: Material 3, thanh điều hướng dưới, nút nổi "Gửi clipboard".
- Token màu/khoảng cách đặt trong `ui/src/theme.css` (CSS variables); animation tôn trọng `prefers-reduced-motion`.

## Data Models

```rust
type DeviceId = String;               // SHA-256 hex fingerprint chứng chỉ

struct Config {                       // config.json
    device_name: String,              // mặc định hostname
    port: u16,                        // 47820
    download_dir: PathBuf,            // mặc định thư mục Downloads của OS
    clipboard_sync: bool,             // true
    auto_accept_from_paired: bool,    // true
    max_clip_bytes: u64,              // 20 MiB
    history_limit: usize,             // 200
    tailscale_discovery: bool,        // true
}

struct PairedPeer {                   // peers.json
    device_id: DeviceId,
    name: String,
    platform: Platform,               // Linux | Windows | MacOs | Android
    cert_der: Vec<u8>,                // để ghim chứng chỉ
    known_addrs: Vec<KnownAddr>,      // tối đa 16, mới nhất trước
    paired_at: i64,
}
struct KnownAddr { addr: SocketAddr, via: Via, last_ok: Option<i64> }

struct Hello { device_id, name, platform, version: String, port: u16, addresses: Vec<SocketAddr> }

struct ClipItem {                     // history.sqlite, bảng clips
    id: Uuid, origin: DeviceId, created_at: i64,
    content: ClipContent, hash: String,  // BLAKE3
}
enum ClipContent { Text(String), Image { png: Vec<u8>, width: u32, height: u32 } }

struct TransferOffer { transfer_id: Uuid, files: Vec<FileEntry> }
struct FileEntry { file_id: u32, rel_path: String, size: u64, blake3: String }
struct TransferView {
    id: Uuid, peer: DeviceId, direction: Direction, state: TransferState,
    files: Vec<FileEntry>, bytes_done: u64, bytes_total: u64,
}
enum TransferState { Pending, Running, Paused /*đang chờ nối lại*/, Done, Failed(String), Cancelled, Rejected }

struct PeerView { device_id, name, platform, paired: bool, online: bool, via: Option<Via>, addr: Option<SocketAddr> }
```

Lưu trữ trong thư mục dữ liệu app (Tauri `app_data_dir`): `identity/cert.der`, `identity/key.der`, `config.json`, `peers.json`, `history.sqlite` (rusqlite, bundled — chạy được cả Android). Trên Unix thư mục này chỉ chủ sở hữu đọc được (`0700`, `key.der` `0600`): trong đó có khóa riêng và lịch sử clipboard.

`rel_path` luôn được làm sạch: bỏ `..`, đường dẫn tuyệt đối, ký tự cấm trên Windows → chặn ghi file ra ngoài thư mục nhận.

## Error Handling

| Tình huống | Xử lý |
|---|---|
| Cổng 47820 bị chiếm | Dùng cổng ngẫu nhiên, quảng bá cổng mới; UI ghi chú "đang dùng cổng X" |
| Một nguồn dò máy lỗi (mDNS không mở được socket, không có `tailscale` CLI) | Nguồn đó tắt + log; các nguồn khác chạy tiếp. UI Cài đặt hiện trạng thái từng nguồn |
| Máy đã ghép đôi không trả lời | 3 lần thất bại → offline; vẫn tiếp tục thử định kỳ mọi địa chỉ đã biết |
| Fingerprint không khớp | Từ chối kết nối, cảnh báo "Máy X có chứng chỉ lạ — có thể bị giả mạo hoặc đã cài lại app"; cho phép ghép đôi lại |
| Máy lạ gọi API cần ghép đôi | `403` |
| Quá nhiều yêu cầu ghép đôi đang chờ (8 tổng, 2 mỗi IP) | Một IP đã đủ 2: `429`. Đủ 8: yêu cầu cũ nhất **chưa hiện mã** bị loại để nhường chỗ (muốn giữ chỗ thì phải hiện hộp thoại); cả 8 đều đang hiện mã thì `429`, máy gửi báo "thử lại sau" |
| Máy gọi hủy hoặc bỏ cuộc sau khi máy nhận đã lưu nó | Máy nhận gỡ máy vừa lưu, báo "ghép đôi chưa xong, hãy ghép đôi lại" |
| Clipboard nhận được lớn hơn `max_clip_bytes` của máy nhận | Không ghi clipboard/lịch sử; trả `too_large` (hoặc `413` nếu quá xa giới hạn), máy gửi không gửi lại |
| `origin` của clipboard item không phải máy gửi | `400` |
| Offer trống, có 2 file trùng đường dẫn, hoặc tổng dung lượng tràn số | Từ chối cả offer, `400` |
| Gửi clipboard khi máy kia offline | Giữ **item mới nhất** cho máy đó, gửi khi nó online lại (không gửi các item cũ hơn) |
| Clipboard quá `max_clip_bytes` | Không sync, UI báo "quá lớn — hãy gửi dạng file" |
| Đọc/ghi clipboard lỗi (Wayland không hỗ trợ, đang bị app khác giữ) | Thử lại lần đọc sau; nếu lỗi liên tục 30s → báo 1 lần trên UI |
| Mất kết nối khi gửi file | Trạng thái `Paused`, tự resume (backoff tối đa 30s, trong 10 phút) rồi `Failed` |
| BLAKE3 không khớp sau khi nhận | Xóa `.part`, gửi lại file đó từ đầu 1 lần; lại sai → `Failed` |
| Hết dung lượng ổ đĩa | Kiểm tra trước khi nhận (offer báo tổng size); hết giữa chừng → `Failed("disk full")` |
| `rel_path` độc hại | Từ chối cả offer, `400` |
| Yêu cầu ghép đôi không được trả lời | Hết hạn sau 60s |

## Testing Strategy

- **Lõi Rust (`cargo test`) — phần lớn test nằm đây**:
  - Unit: fingerprint, mã ghép đôi giống nhau ở 2 bên, phân loại địa chỉ LAN/Tailscale, parse `tailscale status --json` (file mẫu trong `tests/fixtures/`), làm sạch `rel_path`, chống vòng lặp clipboard, `PeerRegistry` (online/offline, chọn đường ưu tiên LAN), Store đọc/ghi/giới hạn lịch sử.
  - Tích hợp: chạy **2–3 `Node` trong cùng tiến trình** trên `127.0.0.1` với cổng ngẫu nhiên, thư mục tạm, `MemoryClipboard`:
    - ghép đôi → 2 bên thấy nhau là paired; máy lạ bị `403`;
    - dò bằng địa chỉ đã biết (tắt mDNS/broadcast) vẫn thấy máy online; tắt 1 node → thành offline;
    - copy ở A → B nhận, không gửi ngược (không vòng lặp); B offline rồi online → nhận item mới nhất;
    - gửi file + thư mục, kiểm nội dung; ngắt giữa chừng (dừng node nhận rồi bật lại) → resume từ offset, file cuối cùng đúng BLAKE3;
    - chứng chỉ bị thay → kết nối bị từ chối.
- **UI (`bun test`)**: chỉ test logic TS thuần (định dạng tốc độ/dung lượng, sắp xếp danh sách máy, map Event → state). Không test DOM.
- **Kiểm tra tay (không tự động được)**: clipboard thật trên Wayland/X11/Windows/macOS, Android foreground service + Share + tile, firewall Windows, gửi qua Tailscale giữa 2 mạng khác nhau (Wi‑Fi nhà ↔ 4G). Có checklist trong `docs/manual-test.md`.

`scripts/test.sh` chạy test theo file: `crates/<crate>/tests/<name>.rs` → `cargo test -p <crate> --test <name>`; `*.test.ts` → `bun test <file>`. Không truyền file → chạy toàn bộ `cargo test --workspace` + `bun test`.

<!-- Thorough mode runs exactly these commands, from the project folder, after you approve this file.
     {files} becomes the task's _Test:_ files. -->
```ppm-test
task: ./scripts/test.sh {files}
suite: ./scripts/test.sh
```
