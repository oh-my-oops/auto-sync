# Changelog

## v0.2.1 [2026-12-07]

Sửa popup ghép đôi bị tràn ra ngoài màn hình điện thoại.

### Sửa
- Popup ghép đôi trên điện thoại giờ nằm gọn trong màn hình: thấy đủ 6 số và hai nút "Từ chối" / "Mã khớp, đồng ý". Popup mã QR, thêm máy bằng IP và xem clipboard cũng vừa màn hình; popup dài thì cuộn được.

## v0.2.0 [2026-12-04]

App tự cập nhật được, ghép đôi an toàn hơn, và xem trước được mục trong lịch sử clipboard. Bản 0.1.0 chưa có cập nhật trong app nên lần này cần cài tay một lần; từ bản sau app tự báo và tự cập nhật.

### Thêm
- Cập nhật ngay trong app: tự kiểm tra bản mới mỗi 6 giờ và hiện dòng "Có bản mới" ở mọi màn hình, hoặc vào Cài đặt → Cập nhật. macOS, Windows và bản AppImage bấm "Cập nhật" là tự tải, kiểm tra chữ ký, cài rồi mở lại. Android tải APK rồi mở trình cài của Android. Linux cài từ pkg.ohmyoops.org thì cập nhật bằng pacman / apt / dnf như mọi gói khác.
- Clipboard: nút xem (con mắt) để đọc trọn đoạn chữ dài hoặc xem ảnh cỡ lớn, không còn phải copy mới xem được.

### Sửa
- Ghép đôi an toàn hơn: mã 6 số do cả hai máy cùng tạo nên máy lạ không thể đoán hay ép mã; cả hai máy đều phải xác nhận mã và chỉ lưu khi cả hai cùng đồng ý; rớt mạng đúng lúc ghép đôi không còn để một bên ghép, một bên không.
- Máy lạ trong mạng không thể gửi dồn yêu cầu ghép đôi để chiếm hết chỗ.
- Khoá và dữ liệu của AutoSync chỉ tài khoản của anh đọc được; "Mở thư mục" chỉ mở các thư mục nhận file.
- Android: app khác không thể giả lệnh "Gửi clipboard" hay lấy file riêng của AutoSync qua chia sẻ.

### Khác
- Windows giờ có bộ cài (`-setup.exe`), tự mở cổng tường lửa khi cài.
- Máy còn bản 0.1.0 không ghép đôi mới được với bản này: nên cập nhật mọi máy lên 0.2.0.

## v0.1.0 [2026-12-02]

Bản đầu tiên: đồng bộ clipboard và gửi file giữa các máy của anh (macOS, Linux, Windows, Android) qua mạng nhà hoặc Tailscale, không cần máy chủ.

### Thêm
- Tự tìm máy cùng mạng (mDNS, UDP broadcast) và qua Tailscale; thêm máy bằng IP.
- Ghép đôi bằng mã 6 số hoặc quét mã QR; dữ liệu mã hoá đầu-cuối.
- Copy ở máy này, dán ở máy kia: text, link, ảnh; có lịch sử clipboard để copy lại.
- Gửi file và cả thư mục, tự nối lại khi rớt mạng, tự chuyển giữa mạng nhà và Tailscale.
- Desktop: icon ở khay hệ thống, tự chạy khi đăng nhập.
- Android: chạy nền, nút "Gửi clipboard" trên thanh thông báo, chia sẻ ảnh/file/text từ app khác sang AutoSync.
