# AutoSync — checklist kiểm tra tay

Những thứ test tự động không chạy được: clipboard thật, Android, firewall Windows, Tailscale giữa 2 mạng khác nhau.
Đánh dấu `[x]` khi đạt; ghi lỗi ngay dưới dòng đó.

## Cài đặt

| Máy | Cách cài |
|---|---|
| Linux (CachyOS) | `scripts/build-linux.sh` → menu **AutoSync** (`~/.local/bin/autosync`) |
| macOS | `scripts/build-macos.sh` → `/Applications/AutoSync.app` |
| Android (LG V40, Lenovo P11) | cắm USB, `scripts/build-android.sh` → cài APK lên mọi máy `adb devices` thấy |
| Windows | `cd src-tauri && bunx @tauri-apps/cli@2 build` trên máy Windows → chạy file `*-setup.exe` |

Lần đầu mở trên Android: bấm **Cho phép** cho thông báo, và trên Android 17 (Lenovo) cho quyền **thiết bị lân cận / mạng cục bộ**. Không cho thì không thấy máy nào.

## 1. Dò máy (Req 2)

- [ ] Mở app trên 2 máy cùng Wi‑Fi: trong ≤ 10 giây mỗi máy thấy máy kia ở **Máy lạ ở gần**.
- [ ] Cài đặt → **Tình trạng dò máy**: mDNS, UDP broadcast, Địa chỉ đã biết đều "Đang chạy" (Tailscale "Đang chạy" trên desktop có cài Tailscale).
- [ ] Tắt Wi‑Fi một máy: máy kia báo **Offline** trong ≤ 30 giây; bật lại → **Online** trong ≤ 15 giây.
- [ ] **Thêm bằng IP**: nhập `192.168.x.y` của máy kia → máy hiện ra ngay.
- [ ] Android bật Tailscale (VPN) + desktop ở mạng khác (4G): máy đã ghép đôi vẫn **Online**, nhãn **Tailscale** (tím).

## 2. Ghép đôi (Req 3)

- [ ] Desktop bấm **Ghép đôi** trên thẻ máy lạ → cả 2 máy hiện cùng mã 6 số; bấm **Mã khớp, xác nhận** bên gửi và **Đồng ý** bên nhận (thứ tự nào cũng được) → thẻ chuyển sang **Đã ghép đôi**.
- [ ] Chỉ bấm một bên (bên gửi không xác nhận, hoặc bên nhận không đồng ý) → hết 60 giây không máy nào ghép đôi.
- [ ] Ghép đôi lại lần nữa → mã 6 số khác lần trước.
- [ ] Bấm **Từ chối** → không ghép đôi, máy gửi báo bị từ chối.
- [ ] Bên gửi bấm **Hủy** → hộp thoại bên nhận tự đóng, không ghép.
- [ ] Để 60 giây không trả lời → hộp thoại tự đóng, không ghép.
- [ ] Android **Quét QR** mã trên desktop (**Mã QR**) → hiện mã 6 số (không cần bấm xác nhận trên điện thoại) → đồng ý trên desktop → ghép đôi.
- [ ] Một máy chạy AutoSync 0.1.0, máy kia chạy bản mới: bấm **Ghép đôi** từ bản mới → báo máy kia cần cập nhật.
- [ ] **Gỡ ghép đôi** (biểu tượng mắt xích) → máy về **Máy lạ**, không nhận clipboard/file nữa.

## 3. Clipboard (Req 4, 5)

- [ ] Desktop copy text → máy desktop kia dán được trong ≤ 2 giây.
- [ ] Desktop copy ảnh (chụp màn hình) → máy kia dán ra ảnh.
- [ ] Desktop copy → Android: có thông báo "Clipboard từ …", dán được trong app bất kỳ.
- [ ] Android copy rồi **mở AutoSync** → desktop nhận (Android 10+ chỉ đọc được clipboard khi app đang mở).
- [ ] Android: kéo thanh thông báo → thêm tile **Gửi clipboard** → copy text ở app khác → bấm tile → desktop nhận.
- [ ] Copy cùng nội dung 2 lần: không gửi lặp; 2 máy không "đá qua đá lại".
- [ ] Tắt 1 máy, copy ở máy kia, bật lại → nhận **mục mới nhất**.
- [ ] Copy ảnh > 20 MB → hiện cảnh báo "quá lớn", không gửi.
- [ ] Màn **Clipboard**: mới nhất ở trên, có tên máy gốc và thời gian; bấm 1 mục → copy lại; tìm kiếm và lọc Text/Ảnh/Link chạy đúng.

## 4. Gửi file (Req 6, 7)

- [ ] Desktop: kéo 1 file thả lên thẻ máy → máy kia nhận vào **Downloads** (Android: `Download/`), có thông báo.
- [ ] Kéo cả thư mục → bên nhận giữ nguyên cấu trúc thư mục con.
- [ ] Android: Thư viện ảnh → Chia sẻ → **AutoSync** → chọn máy → **Gửi**.
- [ ] Android: Chia sẻ một đoạn text → **Gửi vào clipboard mọi máy**.
- [ ] Android: **Chọn file…** trong app → chọn nhiều file → gửi.
- [ ] Tắt **Tự nhận file** ở máy nhận → hiện thẻ **… muốn gửi N file** với Nhận/Từ chối.
- [ ] File trùng tên → lưu thành `ten (1).ext`, không ghi đè.
- [ ] Đang gửi file lớn (> 1 GB) thì tắt Wi‑Fi máy nhận 20 giây rồi bật lại → **Đang chờ nối lại** rồi gửi tiếp từ chỗ dở (không làm lại từ 0).
- [ ] Đang gửi qua LAN thì rút LAN, còn Tailscale → tự chuyển sang Tailscale và chạy tiếp.
- [ ] Bấm **Hủy** ở bên gửi hoặc bên nhận → cả 2 bên báo đã hủy, không để lại file `.part`.
- [ ] Xong → **Mở thư mục** mở đúng thư mục chứa file (desktop).

## 5. Desktop (Req 8)

- [ ] Đóng cửa sổ → app vẫn chạy ở khay hệ thống; vẫn nhận clipboard/file.
- [ ] Khay: **Mở AutoSync**, **Gửi clipboard**, **Thoát** chạy đúng.
- [ ] Bật **Chạy khi đăng nhập** → đăng xuất/đăng nhập lại → app tự chạy ẩn ở khay.
- [ ] Mở app lần 2 → chỉ hiện lại cửa sổ cũ, không chạy 2 bản.
- [ ] Windows: sau khi cài, Windows Firewall có luật **AutoSync TCP 47820**, **AutoSync UDP 47820**, **AutoSync mDNS**; gỡ app thì các luật này bị xóa.
- [ ] macOS: lần đầu nhận clipboard/file không bị Gatekeeper chặn (app tự build, đã gỡ cờ quarantine).

## 6. Android chạy nền (Req 9)

- [ ] Có thông báo thường trực **AutoSync đang chạy**.
- [ ] Bấm Home, khóa màn hình 5 phút → desktop vẫn thấy Android **Online** và gửi file/clipboard tới được.
- [ ] Tắt **Chạy nền** trong Cài đặt → thông báo thường trực biến mất.
- [ ] Tên máy mặc định là tên model (ví dụ "LGE LM-V409N"), sửa được trong Cài đặt.

## 7. Cài đặt (Req 10.6, 10.7)

- [ ] Đổi tên máy → máy kia thấy tên mới trong ≤ 15 giây, không cần khởi động lại.
- [ ] Đổi thư mục nhận (desktop) → file tiếp theo vào thư mục mới.
- [ ] Tắt **Đồng bộ clipboard** → không gửi/nhận clipboard; bật lại chạy ngay.
