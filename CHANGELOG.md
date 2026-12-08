# Changelog

## v0.2.2 [2026-12-08]

Android chạy nền thật sự: nhận clipboard, file và yêu cầu ghép đôi cả khi đã đóng app hay vừa khởi động lại máy. Kèm sửa lỗi quét QR và nhiều chỗ giao diện trên điện thoại.

### Thêm
- Android: phần đồng bộ chạy trong dịch vụ nền, không cần mở app. Vuốt tắt app, khởi động lại máy hay cập nhật app thì AutoSync vẫn tự chạy lại.
- Android: thông báo khi nhận clipboard, nhận xong file, có file gửi đến hoặc có máy xin ghép đôi. Mở app lên là thấy ngay popup nhập mã của máy đang chờ ghép đôi.
- Android: Cài đặt → "Không giới hạn pin" để Android không tắt AutoSync khi máy nghỉ (app cũng hỏi một lần khi mở).
- Điện thoại và tablet có nút "Mã QR" để máy khác quét ghép đôi, không chỉ máy tính như trước.
- Màn hình quét QR mới: khung ngắm, chữ hướng dẫn và nút Hủy.

### Sửa
- Android: mở camera quét QR không còn làm app bị tắt.
- Android: app không còn bị tắt đột ngột khi Android tự chạy lại dịch vụ nền lúc app đang ở nền (hay gặp trên OPPO).
- Android: cài AutoSync lên máy mới cùng tài khoản Google không còn chép "danh tính" của máy cũ sang, khiến hai máy bị coi là một ("đây là chính máy này"). Máy đã bị: xoá dữ liệu AutoSync trên máy mới rồi ghép đôi lại.
- Giao diện điện thoại: popup ghép đôi, mã QR, thêm bằng IP và xem clipboard nằm gọn trong màn hình; tên máy, đường dẫn và địa chỉ dài không còn tràn ra ngoài.
- Màn Thiết bị trên điện thoại gọn hơn: nút "Gửi clipboard" to một hàng, các nút khác xếp đều; radar thành một dải không bị cắt.
- Android: mục Tailscale trong Cài đặt không còn báo "Đang tắt" khi Tailscale đang chạy. Điện thoại không tự dò được máy qua Tailscale, nhưng máy tính tìm thấy điện thoại và đồng bộ qua Tailscale vẫn chạy.

### Khác
- Bản 0.2.1 không được phát hành; mọi thay đổi của nó nằm trong bản này.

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
