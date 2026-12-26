# arc-app tarafından sahip olunan iletiler: hata kodları, belge başlık uyarıları ve yerleşik
# ayarların açıklamaları.
# Tanımlayıcılar crates/arc-app/src/error.rs, application.rs ve settings.rs içinde kayıtlıdır.

app-settings-invalid-key = { $key } ayar anahtarı geçerli değil.
app-settings-duplicate-key = { $key } ayarı zaten kayıtlı.
app-settings-default-mismatch = { $key } ayarının varsayılan değeri türüyle uyuşmuyor.
app-settings-unknown-key = { $key } ayarı yok.
app-settings-type-mismatch = { $key } ayarının değeri türü için geçerli değil.
app-settings-scope-not-allowed = { $key } ayarı { $scope } düzeyinde ayarlanamaz.
app-settings-path-conflict = { $key } ayarı saklanamıyor çünkü dosyada yerini başka bir değer tutuyor.
app-settings-file-read-failed = { $path } ayar dosyası okunamadı.
app-settings-file-write-failed = { $path } ayar dosyası kaydedilemedi.
app-settings-file-malformed = { $path } ayar dosyası hasarlı. Dosyanın adı değiştirildi ve varsayılanlar kullanılıyor.
app-settings-file-too-large = { $path } ayar dosyası çok büyük. Dosyanın adı değiştirildi ve varsayılanlar kullanılıyor.
app-settings-file-set-aside-failed = Hasarlı { $path } ayar dosyasının adı değiştirilemedi.
app-settings-locked = { $key } ayarı sistem ayarlarınca kilitlenmiştir ve burada değiştirilemez.
app-managed-read-failed = Sistem ayar dosyası { $path } okunamadı, bu nedenle uygulama başlatılmadı.
app-managed-invalid = Sistem ayar dosyası { $path } geçerli bir ayar TOML dosyası değil, bu nedenle uygulama başlatılmadı.
app-managed-untrusted = Sistem ayar dosyası { $path } ya da klasörü yönetici tarafından sahiplenilmemiş ya da başka kullanıcılar tarafından yazılabiliyor, bu nedenle uygulama başlatılmadı.
app-locale-invalid-tag = { $tag } metni bir dil etiketi değil.
app-locale-catalog-invalid = { $tag } için ileti kataloğunda hatalar var.
app-locale-catalog-too-large = { $tag } için ileti kataloğu çok büyük.
app-locale-fallback-missing = Yedek dil { $tag } için katalog eksik.
app-log-invalid-config = { $field } günlük ayarı geçerli değil.
app-log-io = Günlük dosyasına yazılamadı.
app-file-none-chosen = Dosya seçilmedi. Bu sistemde dosya penceresi açılmıyorsa komut satırına { $command } path=<dosya> yazın.
app-macro-write-failed = Makro dosyaya yazılamadı.
app-recent-not-found = { $path } dosyası son kullanılanlar arasında yok.
app-thumbnail-too-large = Önizleme resmi izin verilen boyuttan büyük.
app-thumbnail-invalid = Önizleme resmi bir PNG resmi değil.
app-thumbnail-io = Önizleme resmi kaydedilemedi ya da silinemedi.
app-instance-directory = Çalışan uygulamanın kanalının klasörü yalnızca sizin kullanıcı hesabınıza ait değil, bu nedenle dosyalar gönderilmedi.
app-instance-io = Çalışan uygulamaya giden kanal kullanılamadı.
app-instance-busy = Çalışan uygulama zamanında yanıt vermedi.
app-instance-invalid-path = Geçerli metin olmadığı için bir dosya adı çalışan uygulamaya gönderilemiyor.
app-instance-message-too-large = Çalışan uygulamaya gönderilmek için çok fazla dosya verildi.
app-instance-path-too-long = Çalışan uygulamanın kanalının klasörü yerel soket için çok uzun: soket yolu { $length } bayt, sınır ise { $limit } bayt.
app-setting-automation-enabled = Diğer programların yerel otomasyon soketi üzerinden uygulamayı denetlemesine izin verir.
app-setting-automation-grants = Otomasyon istemcileri ve yetkileri; kullanıcı ayarlarında tutulur, burada düzenlenmez.
app-automation-failed = Otomasyon soketi başlatılamadı.
app-automation-client-invalid = İstemci adı boş, çok uzun ya da denetim karakterleri içeriyor.
app-recent-too-many-pinned = Daha fazla dosya sabitlenemez.
app-product-invalid-id = { $id } tanımlayıcısı geçerli değil.
app-product-duplicate = { $id } zaten kayıtlı.
app-product-unknown-type = { $id } çıkarıcısı, kayıtlı olmayan { $type } nesne türünü belirtiyor.
app-file-unsupported-type = { $path } dosyası, bu uygulamanın kullanabileceği türde değil.
app-document-unknown = Belge açık değil.
app-document-read-only = { $path } dosyası salt okunur açık ve kaydedilemez.
app-document-held = { $path } dosyası başka bir sekmede açık; burada kayıt hedefi olamaz.
app-document-unprotected = Bu belge kurtarma ile korunmuyor. Uygulama durursa kaydedilmemiş değişiklikler kaybolur; korumak için kaydedin.
app-document-no-path = Belge henüz kaydedilmedi. Kaydedileceği bir dosya seçin.

app-banner-locked = { $user }, { $host } üzerinde bu dosyayı { $application } ile düzenliyor. Dosya salt okunur açıldı.
app-banner-locked-unknown = Başka bir uygulama bu dosyayı düzenliyor. Dosya salt okunur açıldı.
app-banner-locked-anonymous = Başka bir kullanıcı, { $host } üzerinde bu dosyayı { $application } ile düzenliyor. Dosya salt okunur açıldı.
app-banner-stale-lock = Bu dosya, artık çalışmayan { $application } ile { $host } üzerinde { $user } tarafından kilitli bırakılmış. Kilidi devralana kadar salt okunur açık.
app-banner-stale-lock-anonymous = Bu dosya, artık çalışmayan { $application } ile { $host } üzerinde kilitli bırakılmış. Kilidi devralana kadar salt okunur açık.
app-banner-newer-format = Bu dosya, bu uygulamanın desteklediğinden daha yeni olan { $version } biçiminde kaydedilmiş. Dosya salt okunur açıldı.
app-banner-recovered-copy = Bu değişiklikler yapıldıktan sonra dosya değişti. Değişiklikler, önceki sürüm üzerine yeni bir belge olarak kurtarıldı.

app-setting-ui-language = Kullanıcı arayüzünün dili veya işletim sistemini izlemek için "system".
app-setting-log-level = Günlük dosyalarına yazılan en ayrıntılı düzey.
app-setting-log-max-file-bytes = Bir günlük dosyasının yenisiyle değiştirileceği boyut, bayt cinsinden.
app-setting-log-max-files = Tutulan günlük dosyası sayısı.
app-setting-recent-max-entries = Son kullanılanlar listesinde tutulan sabitlenmemiş dosya sayısı.

app-command-file-new = Yeni
app-command-file-new-description = Yeni, boş bir belge açar.
app-command-file-open = Aç…
app-command-file-open-description = Bir dosyadan belge açar.
app-command-file-save = Kaydet
app-command-file-save-description = Etkin belgeyi dosyasına kaydeder.
app-command-file-save-as = Farklı Kaydet…
app-command-file-save-as-description = Etkin belgeyi başka bir dosyaya kaydeder.
app-command-file-close = Kapat
app-command-file-close-description = Etkin belgeyi kapatır.
app-command-quit = Çık
app-command-quit-description = Kaydedilmemiş değişiklikleri sorduktan sonra uygulamayı sonlandırır.
app-command-full-screen = Tam Ekran
app-command-full-screen-description = Pencereyi tüm ekranda gösterir ya da çerçevesine geri döndürür.
app-command-undo = Geri Al
app-command-undo-description = Etkin belgenin son değişikliğini geri alır.
app-command-redo = Yinele
app-command-redo-description = Etkin belgede geri alınan son değişikliği yineler.
app-command-select = Seç
app-command-select-description = Seçimi değiştirir.
app-command-select-clear = Seçimi Temizle
app-command-select-clear-description = Seçimi temizler.
app-command-macro-record-start = Makro Kaydını Başlat
app-command-macro-record-start-description = Çalıştırdığınız komutları makro olarak kaydetmeye başlar.
app-command-macro-record-stop = Makro Kaydını Durdur
app-command-macro-record-stop-description = Kaydı durdurur ve makroyu bir dosyaya kaydeder.

app-dialog-unsaved = Bu belgede kaydedilmemiş değişiklikler var. Kapatmadan önce kaydedilsin mi?
app-history-command = Komut: { $text }
app-history-ran = Tamamlandı: { $command }
app-history-cancel = *İptal*
app-close-save = Kaydet
app-close-discard = Kaydetme
app-close-cancel = Vazgeç
app-window-failed = Uygulama penceresi açılamadı.
app-window-surface-failed = Grafik aygıtı uygulama penceresine çizim yapamıyor.
app-window-size-refused = Grafik aygıtı bu büyüklükte bir pencereye çizim yapamıyor. Görüntü, çalışan son boyutta kalıyor; pencereyi küçültün.
app-start-ended-early = Önceki açılış, pencere görünmeden sona erdi. Bu açılışta bilgisayar izin veriyorsa çizim başka bir yoldan yapılıyor. Önceki açılışın günlüğü: { $path }

app-menu-file = Dosya
app-menu-edit = Düzenle
app-menu-view = Görünüm
app-menu-view-zoom-extents = Tümünü Sığdır
app-menu-view-reset-layout = Yerleşimi Sıfırla
app-workspaces = Çalışma Alanları
app-workspace-default = Varsayılan
app-workspace-save = Güncelle
app-workspace-save-as = Farklı Kaydet…
app-workspace-rename = Yeniden Adlandır…
app-workspace-delete = Sil
app-workspace-reset = Sıfırla
app-workspace-export = Metin Olarak Kopyala
app-workspace-import = Metinden Ekle…
app-workspace-name = Çalışma alanı adı
app-workspace-text = Çalışma alanı metni
app-workspace-ask-delete = Bu çalışma alanı silinsin mi?
app-workspace-unreadable = Çalışma alanları dosyası okunamıyor; düzen değişiklikleri bu oturumdan sonra saklanmayacak.
app-workspace-name-refused = Bu adda başka bir çalışma alanı var. Farklı bir ad yazın.
app-workspace-ok = Tamam
app-status-cursor = X { $x }   Y { $y }
app-status-no-cursor = X -   Y -

app-banner-take-over = Kilidi devral

app-setting-ui-theme = Renk teması: light, dark, high_contrast_light veya high_contrast_dark.
app-setting-ui-density = Kullanıcı arayüzünün aralıkları: compact, standard veya comfortable.
app-setting-ui-scale = Kullanıcı arayüzünün yüzde olarak boyutu, 75 ile 300 arasında.
app-setting-ui-scroll-device = Çizimi neyle kaydırdığınız: auto (otomatik), mouse (fare) veya touchpad (dokunmatik yüzey). Fare tekerleği yakınlaştırır, dokunmatik yüzey görünümü kaydırır; otomatik seçim aygıtınızı yanlış tanıyorsa birini seçin.

app-settings-search = Ayarlarda ara
app-settings-reset = Sıfırla
app-settings-section-interface = Arayüz
app-settings-section-files = Dosyalar ve günlük
app-settings-section-product = Ürün

app-log-empty = Henüz günlük kaydı yok.

app-recovery-title = Önceki oturumdan kaydedilmemiş değişiklikler
app-recovery-entry = { $name }: { $records } kaydedilmemiş değişiklik
app-recovery-untitled = Adsız belge
app-recovery-unreadable = Bu değişiklikler okunamıyor.
app-recovery-recover = Kurtar
app-recovery-compare = Karşılaştır
app-recovery-discard = Sil
app-recovery-later = Sonra karar ver
app-recovery-compare-base = Kaydedilmiş dosya: { $path }
app-recovery-compare-no-base = Belge hiç kaydedilmedi.
app-recovery-compare-unchanged = Kaydedilmiş dosya, bu değişiklikler yapıldığından beri değişmedi.
app-recovery-compare-changed = Kaydedilmiş dosya değişti veya yok; değişiklikler yeni bir belge olarak kurtarılır.
app-recovery-compare-objects = Kaydedilmiş dosyada { $objects } nesne var.
app-recovery-compare-records = { $records } değişiklik yeniden uygulanır.
app-file-new-done = Yeni belge oluşturuldu.
app-file-opened = { $name } açıldı
app-file-saved = { $name } kaydedildi
app-file-closed = { $name } kapatıldı
app-file-closed-new = Belge kapatıldı.
app-file-kept-open = Belge, kaydedilmemiş değişiklikleri olduğu için kapatılmadı.
app-tab-close = Bu belgeyi kapat
app-status-working = Çizim hazırlanıyor…
app-status-keys = Enter: onayla, Esc: vazgeç
app-ribbon-fold = Araçları gizle (Ctrl+F1)
app-ribbon-unfold = Araçları göster (Ctrl+F1)

app-start-recent = Son belgeler
app-start-recent-none = Son belge yok
app-start-recent-none-hint = Açtığınız veya kaydettiğiniz belgeler burada listelenir. Pencereye dosya da bırakabilirsiniz.
app-start-pin = Üste sabitle
app-start-unpin = Sabitlemeyi kaldır
app-start-forget = Listeden çıkar
app-start-missing = Dosya bulunamadı
app-start-modified-now = Az önce
app-start-modified-minutes = { $count } dakika önce
app-start-modified-hours = { $count } saat önce
app-start-modified-days = { $count ->
    [one] Dün
   *[other] { $count } gün önce
}
app-secrets-invalid = Adres veya anahtar boş.
app-secrets-store = Sistemin kimlik bilgisi deposu kullanılamadı.
