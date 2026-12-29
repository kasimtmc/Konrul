# Konrul API

Konrul, telefonunuzu ve bilgisayarlarınızı yerel ağda birbirine bağlar. Yerel API'si, aynı cihazdaki başka uygulamaların bu bağlantıyı kullanmasını sağlar:
- eşleşmiş cihazları listelemek;
- onlara dosya göndermek ve aktarımları izlemek;
- eşleşmiş bir cihazın dosyalarını, fotoğraflarını, videolarını ve müziğini gezmek;
- bu dosyaları almak ya da indirmeden çalmak.

API Linux, Windows ve Android'de aynıdır: her satırda bir nesne olmak üzere JSON istekleri ve yanıtları. Bu sayfa API sürüm **5**'i anlatır.

*[English](README.md)*

## Hızlı başlangıç

Linux'ta, Konrul açıkken:

```python
import json, os, socket

s = socket.socket(socket.AF_UNIX)
s.connect(os.environ["XDG_RUNTIME_DIR"] + "/airlink-api.sock")
f = s.makefile("rwb")

def call(id, method, params={}):
    f.write((json.dumps({"id": id, "method": method, "params": params}) + "\n").encode())
    f.flush()
    while True:
        line = json.loads(f.readline())
        if line.get("id") == id:
            return line

print(call(1, "hello", {"name": "Uygulamam", "scopes": {"basic": "Dışa aktarılan videoyu telefonunuza göndermek için"}}))
print(call(2, "devices"))
```

İlk `hello` isteği `"state": "asking"` yanıtını verir ve Konrul kullanıcıya sorar. Kullanıcı izin verince `devices` eşleşmiş cihazları listeler.

## Bağlanma

| Platform | Nereye | Notlar |
|---|---|---|
| Linux | Unix soketi `$XDG_RUNTIME_DIR/airlink-api.sock` (yoksa `/tmp/airlink-api-<uid>.sock`) | Yalnızca kullanıcının kendi programları açabilir (izinler 0600). |
| Windows | Named pipe `\\.\pipe\airlink-api-<kullanıcı adı>` | Yalnızca kullanıcının kendi programları; başka bilgisayarlardan bağlanılamaz. |
| Android | `ContentResolver.call(Uri.parse("content://com.plyg.airlink.api"), "request", <istek satırı>, null)` | Her çağrıda bir istek; aşağıya bakın. |

Adres yalnızca Konrul çalışırken vardır. Bağlanamıyorsanız Konrul çalışmıyordur.

### Android'de

```kotlin
val uri = Uri.parse("content://com.plyg.airlink.api")

fun call(line: String): String? =  // bir iş parçacığında: yanıtı bekler
    context.contentResolver.call(uri, "request", line, null)?.getString("response")

val answer = call("""{"id":1,"method":"hello","params":{"name":"Uygulamam","scopes":{"basic":"Fotoğrafları bilgisayarınıza göndermek için"}}}""")
```

- Android 11 ve sonrası sağlayıcıyı uygulamanıza göstersin diye manifest'e ekleyin:
  `<queries><provider android:authorities="com.plyg.airlink.api" /></queries>`
- `call` bir Bundle döndürür; içindeki `"response"` yanıt satırıdır. Konrul kurulu değilse `call` `IllegalArgumentException` fırlatır (bilinmeyen sağlayıcı).
- Çağrı yanıt gelene kadar, en çok 25 saniye bekler. Asla UI iş parçacığında çağırmayın.
- Her isteğe ayrı bir `id` verin. Bir uygulamanın bütün çağrıları Konrul'a tek bağlantıdır ve yanıtlar isteklere `id` ile eşlenir; aynı anda giden, aynı `id`li iki istek (örneğin farklı iş parçacıklarından bir okuma, bir küçük resim ve `devices`) birbirinin yanıtını alabilir. Yanıttaki `id`nin isteğinizinki olduğuna bakın.
- Olaylar kendiliğinden gelmez. Bir iş parçacığında döngüyle isteyin:
  - `{"id": …, "method": "events", "params": {"wait_ms": 20000}}` gönderin.
  - Yanıt `"result": [<olay>, …]` olur: son çağrınızdan beri gelen her şey. En az bir olay için `wait_ms` kadar bekler.
  - Uygulamanız için en çok 1000 olay saklanır.
- Konrul'un ekranda olması gerekmez; arka plan servisi yanıtlar.

#### plyGround uygulamaları: fırlatmanın gönderdiği

Telefon fırlatılınca Konrul ekrandaki uygulamanın gösterdiğini gönderir. Konrul yalnızca telefonun fırlatıldığını
söyler; ekrandaki plyGround uygulaması (Sergi, Raf, Tını) neyin gönderileceğini yanıtlar. Erişilebilirlik servisi
açık da olsa kapalı da olsa böyledir:

- Konrul sıralı `com.plyg.airlink.action.FLUNG` yayınını gönderir; bunu yalnızca `com.plyg.permission.AIRLINK_API`
  imza iznine sahip uygulamalar alır.
- Uygulama alıcısını yalnızca ekrandayken (`onResume`'dan `onPause`'a) kaydeder; bu izinle ve Android 13 ve sonrasında
  `RECEIVER_EXPORTED` ile. Böylece yayını yalnızca ekrandaki uygulama alır:

  ```kotlin
  val flung = object : BroadcastReceiver() {
      override fun onReceive(context: Context, intent: Intent) {
          resultCode = Activity.RESULT_OK
          setResultExtras(bundleOf("com.plyg.airlink.extra.URIS" to arrayListOf(shownUri.toString())))
      }
  }
  // onResume:
  ContextCompat.registerReceiver(this, flung, IntentFilter("com.plyg.airlink.action.FLUNG"),
      "com.plyg.permission.AIRLINK_API", null, ContextCompat.RECEIVER_EXPORTED)
  // onPause:
  unregisterReceiver(flung)
  ```
- Yanıt: `RESULT_OK` ve `com.plyg.airlink.extra.URIS`, Konrul'un okuyabileceği `content://` ya da `file://`
  adreslerinin metin listesi. Boş liste gönderilecek bir şey olmadığı anlamına gelir (Konrul o zaman çalanı gönderir
  ya da bir şey bulunamadığını söyler). Yanıtı `onReceive` içinde verin.
- Hiçbir uygulama yanıt vermezse Konrul her uygulamadaki gibi devam eder: erişilebilirlik servisi açıksa ekranı okur,
  eski bir plyGround uygulamasına da `content://<paket>.airlink/shown` sağlayıcısını sorar (`uri` sütunlu satırlar).

## Satırlar

- **İstek:** `{"id": <herhangi bir JSON değeri>, "method": "<ad>", "params": {…}}`. `params` yazılmayabilir.
- **Yanıt:** `{"id": <aynısı>, "result": …}` ya da `{"id": <aynısı>, "error": {"code": "<kod>"}}`. Yanıtlar herhangi bir sırayla gelebilir; `id` ile eşleştirin.
- **Olay:** `{"event": "<ad>", …}`, `id` taşımaz. Masaüstü bağlantılarına olaylar `subscribe`'dan sonra gelir; `access`, `files.got` ve `files.copied` her zaman gelir.

## Erişim

Bir uygulama Konrul'u kullanmadan önce Konrul kullanıcıya sorar.

- **plyGround'un kendi uygulamaları** (Sergi, Raf, Tını ve ileride gelecekler) izin gerektirmez; **Diğer uygulamalar** ayarı onları ilgilendirmez.
  - Android'de bunlar Konrul'un anahtarıyla imzalanmış uygulamalardır.
  - Bilgisayarda Konrul onları program adlarından tanır (`sergi`, `raf`, `tini`; başında `plyground-` olabilir, `sergi-0711691057901d8b` gibi bir cargo derlemesi de sayılır), ayrıca `plyground-<ad>` adlı her programı; bir Flatpak'ı `com.plyg.` kimliğinden.
- **Diğer her uygulama** API'yi ancak şu koşulların hepsi sağlanırsa kullanabilir:
  1. Kullanıcı **Ayarlar → Diğer uygulamalar → Diğer uygulamalar Konrul'u kullanabilsin** anahtarını açmıştır. Bu anahtar varsayılan olarak kapalıdır; kapalıyken her istek `apps_disabled` yanıtını alır.
  2. Uygulama `hello`'da hangi kapsamları kullandığını ve her birini **ne için** kullandığını bildirmiştir. Yalnızca bu kapsamları kullanabilir (ötekiler `undeclared` yanıtını alır).
  3. Kullanıcı izin vermiştir. Konrul uygulamanın kapsamlarını gerekçeleriyle birlikte gösterir: penceresinde, tepsi panelinde ve bir bildirimde; **Her zaman izin ver**, **30 gün izin ver** ve **Reddet** seçenekleriyle.

Uygulamanız, kullanıcının reddettiği ya da kapattığı bir kapsam olmadan işini yapamıyorsa bu uygulamanızın sorunudur: Konrul yeniden sormaz.

Konrul uygulamaları şuna göre ayırt eder:

| Platform | Uygulamayı ne tanımlar |
|---|---|
| Linux | Programın yolu ya da Flatpak kimliği. Bir yorumlayıcının (Python, Node, bir kabuk, Java ve diğerleri) çalıştırdığı betik için yorumlayıcının yolu ve betiğin yolu (ya da `-m <modül>`); betik dosyası çalıştırmayan bir yorumlayıcı (`-c`, `-e`, istem) `not_allowed` ile reddedilir. |
| Windows | `.exe` dosyasının yolu. Yorumlayıcıyla çalışan betikler şimdilik reddedilir (`not_allowed`): onları `.exe` olarak paketleyin. |
| Android | Paket adı ve imza sertifikası: sonradan başka bir uygulama aynı paket adını alırsa kullanıcının yanıtı unutulur ve Konrul yeniden sorar. |

Geçici bir klasörden ya da İndirilenler'den (ya da herkesin yazabildiği bir klasörden) çalışan bir uygulamaya soru bir uyarıyla sorulur.

Kullanıcının yanıtı hatırlanır:
- **Her zaman izin ver** kullanıcı değiştirene kadar geçerlidir. **30 gün izin ver** 30 gün sonra biter; uygulama yeniden ihtiyaç duyduğunda Konrul yeniden sorar.
- **Reddet** bir daha sorulmaz.
- 60 gün Konrul'u kullanmayan bir uygulamanın izinleri düşer; Konrul bir dahaki sefere yeniden sorar.
- Kullanıcı **Ayarlar → Diğer uygulamalar**'da her uygulamanın kapsamlarını gerekçeleriyle ve en son ne zaman kullanıldıklarıyla, son etkinliğini görür ve her kapsamı ayrı ayrı kapatıp açabilir.
- Kullanıcı orada bir uygulamayı bazı cihazlarla ve bazı klasörlerle (o cihazlardaki tam yollar) de sınırlayabilir. Bunların dışına çıkan istek `outside_limits` yanıtını alır; `devices` ve `devices` olayı yalnızca izin verilen cihazları listeler; `media.list` sayfaları yalnızca klasörlerin içindeki öğeleri içerir (`total` cihazın sayısı olarak kalır), `media.thumb` yalnızca listelenen öğeler için çalışır. Kapatılan kapsam `denied` yanıtını alır ve yeniden sorulmaz. Uygulamayı kaldırmak her şeyi unutturur; Konrul o zaman yeniden sorar.
- Sonraki bir `hello` izin verilmiş bir kapsam için farklı bir gerekçe verirse uygulamanın izin verilmiş **tüm** kapsamları geri alınır ve yeni gerekçelerle yeniden sorulur (`hello` `asking` yanıtını verir). Reddedilirse kalıcı olarak geri alınır. Reddedilen kapsam reddedilmiş kalır.

### Kapsamlar

| Kapsam | Yöntemler |
|---|---|
| `basic` | `devices`, `subscribe`, `send`, `transfers`, `cancel`, `received`, `clip`, `paste` |
| `files` | Başka bir cihazın dosyalarına bakmak ve onları almak: `files.list`, `files.thumb`, `files.get`, `files.read`, `files.stream`, `media.*` |
| `files.write` | Başka bir cihazın dosyalarını değiştirmek: `files.mkdir`, `files.rename`, `files.delete`, `files.copy`, `files.move`, `files.upload` |

`hello`, `status`, `unsubscribe` ve `events` kapsam gerektirmez.

### hello

İşe `hello` ile başlayın. Uygulamanızın adını Konrul'un sorusunda gösterir ve kullandığınız kapsamları, her birinin ne için olduğuyla birlikte kendi sözlerinizle (en çok 300 karakter) bildirir. Kullanıcı bu gerekçeleri okur:

```json
{"id": 1, "method": "hello", "params": {"name": "Uygulamam", "scopes": {
  "basic": "Seçtiğiniz fotoğrafları bilgisayarınıza göndermek için",
  "files": "Seçebilmeniz için telefonunuzdaki fotoğrafları göstermek için"}}}
```

```json
{"id": 1, "result": {"api_version": 6, "app": "Uygulamam", "plyground": false, "state": "asking", "granted": []}}
```

`scopes` yoksa, bir listeyse ya da bir kapsamın gerekçesi yoksa `hello` `purpose_required`, var olmayan bir kapsam için `unknown_scope` yanıtını verir. plyGround'un uygulamaları yine düz bir liste (`["basic", "files"]`) verebilir ya da hiç vermeyebilir.

`state` şunlardan biridir:

| Durum | Anlamı |
|---|---|
| `granted` | İstenen her şeye izin var. |
| `asking` | Kullanıcıya şu an soruluyor; yanıt verince bir `access` olayı gelir. |
| `denied` | Kullanıcı istediğinizi reddetti (ya da kapattı). Uygulamayı Ayarlar'dan kaldırana kadar bir daha sorulmaz. `granted` yine kullanabileceklerinizi listeler. |
| `disabled` | "Diğer uygulamalar Konrul'u kullanabilsin" kapalı. |

`granted` şimdiye kadar izin verilen kapsamları listeler.

`hello` olmadan kapsam gerektiren her istek `undeclared` yanıtını alır. `hello`'nuzda bulunmayan bir kapsamı gerektiren istek de öyle: o kapsamla birlikte `hello`'yu yeniden gönderin.

`access` olayı uygulamanızın her bağlantısına gönderilir:

```json
{"event": "access", "granted": ["basic", "files"], "denied": false}
```

Kullanıcı Ayarlar'da bir kapsamı kapatıp açtığında ya da 30 gün dolduğunda da gelir (o zaman `granted` boştur; sonraki istek yeniden sorar):

```json
{"event": "access", "granted": ["basic"], "denied": true}
```

Android'de bu olayı `events` ile okuyun.

## Yöntemler

### Cihazlar ve aktarımlar

| Yöntem | Kapsam | Parametreler | Sonuç |
|---|---|---|---|
| `status` | — | — | `{api_version, ready, device_id, name, platform, fling_target}` |
| `devices` | basic | — | `[{id, name, platform, online, takes_fling}]`: eşleşmiş her cihaz. `platform` `android`, `linux` ya da `windows` olur. |
| `subscribe` / `unsubscribe` | basic / — | — | `{}`. Bu bağlantıda `transfer`, `devices` ve `received` olaylarını başlatır ya da durdurur. Bağlantı kapanınca da dururlar. |
| `send` | basic | `device` (kimlik; son kullanılan bilgisayar için `""`), `paths` (bu cihazdaki mutlak dosya ya da klasör yolları) | `{transfer_id}`. Klasörün yapısı korunur. |
| `transfers` | basic | — | Aktarım satırları: sürenler ve son bir dakika içinde bitenler. |
| `cancel` | basic | `transfer_id` | `{}`. Listelenen her aktarımda çalışır, gelenlerde de. |
| `received` | basic | — | Son 50 gelen, en eskisi önce: `[{transfer_id, device_id, paths, at}]`. `at`, 1970'ten beri geçen milisaniyedir. |
| `clip` | basic | `types` (isteğe bağlı: uygulamanın aldığı türler; her biri bir MIME türü `image/png`, ilk yarısı `image/`, `audio/` ya da bir uzantı `flac`; yoksa hepsi) | "Konrul'dan yapıştır"ın şimdi yapıştıracakları: `{source, device_id, count, names, cut}`. `source`: `copied` (başka bir cihazda Konrul'un Dosyalar'ında kopyalanan ya da kesilen dosyalar, `device_id` o cihazınki), `received` (bu bilgisayara en son gelen dosyalar) ya da `""` (hiçbir şey; menü öğesini gizleyin ya da soluk gösterin). İkisinden `types` türünde dosyası olan yenisi seçilir. `types` verilince klasörler sayılmaz. `features` içinde `paste` olan yerde. |
| `paste` | basic | `dir` (bu bilgisayarda mutlak bir klasör yolu), `types` (`clip`'teki gibi) | `{count, paste_id}`: o kadar öğe `dir`'e yapıştırılıyor; bitince Konrul kullanıcıya söyler, abonelere de nereye gittiklerini `pasted` olayıyla bildirir. Kesilenler öteki cihazdan kalkar. `nothing_to_paste`, `device_offline`, `bad_request` (`dir` klasör değil). `features` içinde `paste` olan yerde. |

**Aktarım satırları**

| Alan | Anlamı |
|---|---|
| `id`, `device_id` | Aktarım ve karşı cihaz. |
| `name` | O an gönderilen dosya. |
| `files_done`, `files_total`, `bytes_done`, `bytes_total` | İlerleme. |
| `state` | `queued`, `running`, `done`, `failed` ya da `cancelled`. Karşı cihazın kullanıcısının kabulünü bekleyen bir gönderim `queued` kalır. |
| `error` | Aktarım başarısız olduysa ya da iptal edildiyse bir metin, değilse `""`. |
| `direction` | `outgoing` ya da `incoming`; iki başka cihaz arasındaki kopya için `relay` (`to` ile `files.copy` / `files.move`). |
| `from_device_id`, `move` | Bir `relay` satırının: dosyaların bulunduğu cihaz (`device_id` gittikleri cihazdır) ve taşıma olup olmadığı. |
| `origin` | Bir uygulamanın başlattığı aktarımlar için `api`, diğerleri için `airlink`. |

### Başka bir cihazın dosyaları (kapsamlar `files` ve `files.write`)

Bunların hepsi `device` alır. Yollar, `files.list`'in verdiği gibi, o cihazın kendi mutlak yollarıdır.

| Yöntem | Parametreler | Sonuç |
|---|---|---|
| `files.list` | `path` (kökü için `""`), `offset` (varsayılan 0), `limit` (varsayılan: hepsi; Android'de bir binder yanıtının sınırı yüzünden en çok 2000) | `{path, root, entries: [{name, dir, size, mtime}], offset, total}`: `total` klasördeki öğe sayısıdır; devamı için `offset + entries.length`'ten isteyin. |
| `files.search` | `path` (altında aranacak klasör, kök için `""`), `query`, `hidden` (varsayılan false), `offset` (varsayılan 0), `limit` (en çok 2000; Android'de 1000), `cancel` (true: durdurur) | `{path, query, entries: [{path, name, dir, size, mtime}], offset, total, done, cut}`: `path`'in altında, alt klasörler dahil, adında `query` geçen öğeler. Büyük-küçük harf fark etmez; Türkçe i, I, İ ve ı aynı harf sayılır. Önce sığ klasörler gelir. Bir klasöre giden bağlantı listelenir ama içinde aranmaz. Gizli öğeler ve gizli klasörlerin içi yalnız `hidden` ile aranır. Arama cihazda çalışır: ilk çağrı başlatır ve o ana kadar bulunanları döner. Aynı `path`, `query` ve `hidden` ile `offset + entries.length`'ten (saniyede birkaç kez) `done` gelene kadar yeniden isteyin. `total` o ana kadar bulunan sayıdır; `cut`: 5000'de durdu. 30 saniye sorulmayan arama durur; bir cihaz başka bir cihazdan en çok dört arama tutar. Her öğenin `path`'i o cihazdaki tam yoldur, files.list'teki gibi. Konrul'unda bu olmayan bir cihaz `timeout` döner. |
| `files.thumb` | `path` (bir resim, video ya da şarkı), `size` (32–1024, varsayılan 256) | `{path, image}`: uzun kenarı en çok `size` olan küçük bir JPEG, base64. Video yaklaşık birinci saniyedeki karesini dik olarak, şarkı gömülü kapağını verir (bilgisayar klasördeki kapak resmini de alır). Yoksa `no_thumb`; bu kalıcıdır, yeniden sormayın. Başka tür dosya: `not_a_picture`. Video ve şarkı: `features` içinde `files.thumb.media` olan yerde. |
| `files.mkdir` | `path` (üst klasör), `name` | `{changed}`: değişen klasör. |
| `files.rename` | `path`, `name` | `{changed}` |
| `files.delete` | `paths` | `{changed}`: o cihazın çöp kutusuna taşınır (Android: medya deposununki, 30 gün tutulur; bilgisayar: kendi çöp kutusu). |
| `files.copy` / `files.move` | `paths`, `dir` (ikisi de o cihazda) | `{changed}` |
| `to` ile `files.copy` / `files.move` | `paths` (`device`'ta), `to` (eşleşmiş başka bir cihazın kimliği), `dir` (`to`'da) | Hemen `{transfer_id}`. "İki başka cihaz arasında" bölümüne bakın. |
| `files.get` | `paths`, `dest` (bu cihazda mutlak bir klasör; yoksa oluşturulur) | Hemen `{transfer_id}`. Ardından `transfer` olayları, sonra son yollarla bir `files.got` olayı. |
| `files.upload` | `paths` (bu cihazda), `dir` (o cihazda) | `{transfer_id}` |
| `files.read` | `path`, `offset` (varsayılan 0), `length` (varsayılan ve en çok 524288; Android'de bir binder yanıtının sınırı yüzünden 262144) | `{path, offset, size, data}`. `data` base64'tür ve dosyanın sonunda daha kısa olur; `size` dosyanın tamamının boyutudur. |
| `files.stream` | `path`, isteğe bağlı `quality` (`"original"`, varsayılan, ya da `"preview"`) | `{url, size, quality}`; önizlemede ayrıca `seekable: false`. "İndirmeden çalmak" bölümüne bakın. |

Nelere erişilebilir:
- Bir bilgisayar yalnızca **Ayarlar → Dosyalarımı eşleşmiş cihazlarla paylaş** açıkken yanıt verir (değilse `not_shared`). O zaman ev klasörü gezilebilir.
- Bir telefon, Konrul'un Tüm dosyalar izni varsa depolamasını paylaşır (değilse `no_permission`).

`files.get` üzerine notlar:
- `dest`'te adı alınmış bir dosya " (2)", " (3)" diye adlandırılır.
- `files.got` olayı `{transfer_id, device_id, paths}` biçimindedir.

İki başka cihaz arasında (`to` ile `files.copy` / `files.move`): `device` dosyaları doğrudan `to`'ya gönderir; bu cihazdan geçmezler.
- Yanıt hemen `{transfer_id}`'dir. Ardından `transfer` olayları gelir (`direction: "relay"`): `to` kabul edene kadar `queued`, sonra baytlarla `running` (saniyede en çok iki kez), sonra `done` ya da `failed`. Taşımada dosyalar hepsi `to`'ya varınca `device`'tan silinir.
- Ardından bir `files.copied` olayı gelir, `{transfer_id, device_id, from_device_id, paths}`: öğelerin `to`'daki yerleri (dolu bir ad " (2)", " (3)" … alır). `done` satırından hemen önce ya da sonra gelebilir.
- İki cihaz da bu cihazla eşleşmiş ve çevrimiçi olmalı (`not_paired`, `device_offline`). `to` dosyalarını diğer yöntemlerdeki gibi paylaşmalı; reddederse satır o kodla başarısız olur (`not_shared`, `no_permission`, `dir` için `not_found`).
- `device` ile `to` birbiriyle de eşleşmiş olmalı; değilse satır `not_paired` ile başarısız olur. `device`'ın Konrul'u 20 sn bir şey demezse (bunun için fazla eski), `to` 15 sn yanıt vermezse ya da süren bir kopya bir dakika sessiz kalırsa satır `timeout` ile başarısız olur.
- `to`'nun kullanıcısı dosyaların geldiğini her zamanki gibi görür.
- Sorulabildiği yerde `features` içinde `files.relay` vardır. Diğer iki cihazın da bunu bilen bir Konrul'u olmalı.
- Android'de Konrul'un kendi klasörü dışına yazabilmesi için Tüm dosyalar izni gerekir. İzin yoksa dosyalar Konrul'un indirme klasöründe kalır; `paths` nerede olduklarını söyler.

### Fotoğraflar, videolar ve müzik (kapsam `files`)

Bunların hepsi `device` alır. `kind`, `visual` (fotoğraflar ve videolar; varsayılan) ya da `audio` (müzik) olur.

| Yöntem | Parametreler | Sonuç |
|---|---|---|
| `media.list` | `kind`, `offset` (varsayılan 0) | `{offset, total, items}`, sayfa başına 120 öğe. `offset` 0 listeyi yeniden tarar; sonraki sayfalar o taramanın devamıdır. |
| `media.thumb` | `kind`, `id`, `size` (32–2048, varsayılan 256) | `{id, image}`: base64 JPEG ya da PNG, uzun kenarı yaklaşık `size` piksel, en çok ~230 KiB (büyükse daha düşük kalitede ya da daha küçük). `audio` için albüm kapağı. |

**Bir `visual` öğesi:** `{id, name, path, album, size, date, video, width, height, duration}`

- En yeni önce gelir.
- `album`, bulunduğu klasördür.
- `date`, çekildiği zamandır; 1970'ten beri ms (yoksa dosyanın değiştirilme zamanı).
- `width` ve `height`, EXIF döndürmesinden önceki saklanan boyutlardır.
- `duration`, bir videonun ms cinsinden süresidir.

**Bir `audio` öğesi:** `{id, name, path, size, date, title, artist, album, track, duration, sample_rate, bits_per_sample, bitrate}`

- Sanatçıya, albüme, parça numarasına, sonra başlığa göre sıralanır.
- `duration` ms cinsindendir.
- `sample_rate` (Hz), `bits_per_sample` (yalnız kayıpsız dosyalar: FLAC, WAV, ALAC) ve `bitrate` (saniyede bit) bilinmiyorsa 0'dır.
- Bilinmeyen değerler: `track` 0; `artist` ve `album` `""` olur.

Öğeler nereden gelir:

| | Telefon | Bilgisayar |
|---|---|---|
| Fotoğraflar ve videolar | Android'in medya deposu | Resimler ve Videolar klasörleri |
| Müzik | Android'in müzik saydıkları | Müzik klasörü |
| Şarkı etiketleri | Android'in medya deposu | MP3, FLAC, Ogg Vorbis/Opus, M4A ve WAV dosyalarından okunur |

Bilgisayarda:
- Videoların boyutu, süresi ve küçük resmi yoktur.
- Kapağı olmayan bir şarkı `no_thumb` yanıtını alır. Bilgisayardaki bir videonun resmi, birinci saniyesindeki (ya da ilk) karesidir.

Bir öğenin `path`'ini almak için `files.get`'e, çalmak için `files.stream`'e verin.

### İndirmeden çalmak

`files.stream`, `http://127.0.0.1:<port>/<anahtar>/<ad>` gibi bir `url` döndürür. Bunu herhangi bir oynatıcıya sıradan bir adres gibi verin: ExoPlayer/Media3, GStreamer, FFmpeg, libVLC ya da bir web görünümünün `<audio>`/`<video>`'su.

Nasıl çalışır:
- Konrul `GET` ve `HEAD` isteklerini bayt aralıklarıyla (`Range`, `206 Partial Content`) yanıtlar; böylece ileri sarma çalışır.
- `Content-Type` dosyanın adından belirlenir.
- Konrul dosyayı, oynatıcı istedikçe karşı cihazdan 512 KiB'lık parçalarla ve bir parça önden okur.

Bilinmesi gerekenler:
- Anahtar, adresin güvencesidir. Adresi paylaşmayın.
- Verildikten sonra 5 dakika kullanılmayan ya da son isteğinden 30 dakika sonra adres geçersiz olur: yeniden isteyin.
- Linux ve Windows'ta adresi yalnızca sizin uygulamanız kullanabilir (Linux'ta uygulamanızın başlattığı programlar da, örneğin çalıştırdığınız bir oynatıcı). Konrul bağlantının sürecine bakar; başka bir program `403` alır. Android bunu öğrenemez: orada adresi gizliliği ve kısa ömrü korur.
- Adres Konrul çalıştığı sürece geçerlidir. Konrul yeniden başlarsa yeniden isteyin.

Bir bilgisayardaki videonun hafif bir kopyası (`quality: "preview"`): yavaş ağdaki bir telefon ya da oynatıcısının çalamadığı bir video için.
- Bilgisayar onu oynatıldıkça yapar: 720p (kısa kenarı; daha küçük bir video boyunu korur), H.264 ve AAC, parçalı MP4 olarak (`ftyp` ve `moov`, sonra her saniye anahtar kareyle başlayan bir `moof` ve `mdat`). HDR, SDR'ye çevrilir.
- `size` 0'dır: uzunluk bilinmez. Konrul `GET` ve `HEAD`'i `Content-Length` olmadan ve `Accept-Ranges: none` ile yanıtlar, video bitince yanıtı kapatır. Oynatıcı onu geldikçe çalar (ExoPlayer/Media3 ve KompozR'ın oynatıcısı çalar); süresi ve ileri sarması yoktur.
- İleri sarmak için aynı `url`'yi `?start_ms=<ms>` ile açın. Yeni yanıt o andan ya da biraz öncesinden başlar (bazı bilgisayarlarda ondan önceki anahtar kareden); oynatıcının konumu orada 0'dan başlar, başlangıcı siz ekleyin.
- Her istek bilgisayarda ayrı bir kopyadır; oynatıcı bağlantıyı kapatınca ya da bir dakika okunmayınca durur. Bir cihaz aynı anda en çok 3 tane yaptırır (en eskisi durur).
- Yalnızca bir bilgisayarın videoları (adının uzantısına göre): başka bir dosya için `not_a_video`, bir telefonunki için `unsupported`. Yapamayan (H.264 ya da AAC kodlayıcısı olmayan) ya da Konrul'u eski bir bilgisayar `GET`'i `502` ile yanıtlar. Konuştuğunuz Konrul isteyebiliyorsa `features` içinde `files.stream.preview` vardır.
- Android'de uygulamanız 127.0.0.1'e düz HTTP'ye izin vermelidir. `res/xml/network_security_config.xml` içinde:

  ```xml
  <network-security-config>
    <domain-config cleartextTrafficPermitted="true">
      <domain includeSubdomains="false">127.0.0.1</domain>
    </domain-config>
  </network-security-config>
  ```

- Karşı cihaz ilk parçayı veremezse yanıt `502` olur. Daha sonra verememesi yanıtı erken bitirir.

### plyGround uygulamaları arasında mesajlar

Bunları yalnızca plyGround'un kendi uygulamaları kullanabilir (ötekiler `not_allowed` alır). Bir uygulama eşleşmiş bir cihazdaki bir uygulamaya JSON bir gövde gönderir; Konrul onu taşır ve içine bakmaz. Uygulamalar kısa adlarıyla anılır: `tini`, `sergi`, `raf`.

| Yöntem | Parametreler | Sonuç |
|---|---|---|
| `apps.send` | `device`, `app`, `body` (herhangi bir JSON, metin olarak en çok 64 KiB), `open` (varsayılan false) | Karşı cihazın Konrul'u teslim edince `{}`. |
| `apps.has` | `device`, `app` | `{installed, running}` |

Oradaki uygulama, açık her bağlantısında bir `apps.message` olayı alır (`subscribe` gerekmez):

```json
{"event": "apps.message", "device": "<gönderen cihazın kimliği>", "app": "tini", "body": {"tini": 1, "play": "…"}}
```

- `device` bu cihazın kendisi olabilir (kendi id'si ya da `""`): mesajı bu cihazdaki uygulama alır, aynı biçimde açılır; `apps.has` bu cihaz için yanıtlar. `apps.message`'ın `device`'ı o zaman bu cihazın id'sidir.
- Uygulama orada çalışmıyorsa `apps.send` `not_running` yanıtını verir; `open` true ise Konrul onu başlatır.
  - Bilgisayarda Konrul programı en son bağlandığı yerden başlatır (yoksa `PATH`'teki `<app>` / `plyground-<app>`, ya da Flatpak'ı) ve mesajı onun için 15 saniye tutar. Uygulama ilk isteğini yapar yapmaz mesaj gelir.
  - Android'de Konrul, uygulamanın `com.plyg.permission.AIRLINK_API` arkasında `com.plyg.airlink.action.APP_MESSAGE` eylemini alan dışa açık hizmetini ön plan hizmeti olarak başlatır (uygulama birkaç saniye içinde `startForeground` çağırmalıdır). `open` ile bunu uygulama çalışırken de yapar: arka plandaki bir uygulama kendi ön plan hizmetini başlatamaz ve Android onsuz sesini kısar; mesaj o zaman yalnız bu başlatmayla gelir, ayrıca olay olarak gelmez. Böyle bir hizmeti olmayan ya da Android'in başlatmadığı uygulamaya aynı eylemle açık bir yayın gider; bu yayın uygulamanın sürecini başlatır. Bazı telefonlar (Xiaomi) çalışmayan bir uygulamayı yayın için başlatmaz; bu yüzden uygulama bağlı değilse mesaj ayrıca 15 sn saklanır ve ilk bağlantısında (kullanıcı ya da gönderen uygulama onu açınca) `apps.message` olayı olarak gelir. Alıcısı mesajı almış bir uygulama onu bu yolla bir kez daha alabilir. İkisini de yalnızca `com.plyg.permission.AIRLINK_API` iznine sahip olanlar gönderebilir. Manifest'te hizmeti ya da bir alıcıyı tanımlayın. Ekler: `com.plyg.airlink.extra.DEVICE`, `com.plyg.airlink.extra.APP` (gönderen) ve `com.plyg.airlink.extra.BODY` (JSON metni olarak gövde).
  - Android'de bir uygulama Konrul'u çağırmayı sürdürdükçe (45 saniye içinde) çalışıyor sayılır; örneğin `events`'te bekleyerek.
- Hatalar: `not_paired`, `device_offline`, `app_missing` (orada yüklü değil), `not_running`, `too_big`, `timeout`.
- Konrul bunlar için kullanıcıya bir şey sormaz. Bir cihazın mesajlarını kabul edip etmemeyi sormak alan uygulamanın işidir.

## Olaylar

| Olay | Alanlar | Ne zaman gelir |
|---|---|---|
| `transfer` | `transfer`: bir aktarım satırı | `subscribe`'dan sonra; bir aktarım sürerken saniyede en çok 4 kez |
| `devices` | `devices`: `devices`'ın döndürdüğü gibi | `subscribe`'dan sonra, eşleşmiş cihazlar değişince |
| `received` | `transfer_id`, `device_id`, `paths`, `at` | `subscribe`'dan sonra, dosya gelince (`files.get`'in getirdikleri hariç) |
| `pasted` | `paste_id`, `dir`, `paths` | `subscribe`'dan sonra, bir `paste` bitince: yapıştırılanların mutlak yolları; `dir`'de aynı adlı bir şey varsa kendi adıyla (`ad (2).flac`). Hiçbiri yapıştırılamadıysa boş. Başka cihazdan gelenler, alındıktan sonra bildirilir. |
| `files.got` | `transfer_id`, `device_id`, `paths` | her zaman, bir `files.get` bitince |
| `files.copied` | `transfer_id`, `device_id`, `from_device_id`, `paths` | her zaman, iki başka cihaz arasındaki bir kopya öğelerini yerleştirince |
| `access` | `granted`, `denied` | her zaman, kullanıcı uygulamanız için yanıt verince |

## Hata kodları

| Kod | Anlamı |
|---|---|
| `bad_request` | Eksik ya da boş bir parametre, ya da istek olmayan bir satır. |
| `unknown_method` | Böyle bir yöntem yok. |
| `not_ready` | Konrul henüz açılıyor. |
| `apps_disabled` | "Diğer uygulamalar Konrul'u kullanabilsin" kapalı. |
| `asking` | Kullanıcıya şu an soruluyor. `access` olayını bekleyin. |
| `denied` | Kullanıcı uygulamanızı reddetti ya da bu kapsamı kapattı. |
| `undeclared` | `hello`'nuz bu kapsamı bildirmedi (ya da `hello` yok). |
| `purpose_required` | Her kapsam için gerekçe verilmeyen `hello`. |
| `unknown_scope` | `hello` var olmayan bir kapsam bildirdi. |
| `outside_limits` | Kullanıcının uygulamanız için koyduğu sınırların dışında bir cihaz ya da klasör. |
| `not_allowed` | Konrul hangi uygulama olduğunuzu anlayamadı, ya da `apps.*` plyGround'un olmayan bir uygulamadan geldi. |
| `app_missing`, `not_running` | `apps.send` / `apps.has`: o uygulama o cihazda yok, ya da çalışmıyor ve `open` istenmedi. |
| `too_big` | 64 KiB'tan büyük bir `apps.send` gövdesi; Android'de bir binder çağrısının taşıyabileceğinden (yaklaşık 1 MB) büyük bir yanıt. |
| `not_paired`, `device_offline`, `no_device` | O cihaz şu an kullanılamıyor. |
| `read_failed` | Bu cihazdaki bir yol mutlak değil ya da yok. |
| `write_failed` | `dest` oluşturulamıyor. |
| `timeout` | Karşı cihaz 20 saniyede yanıt vermedi: ayrıldı ya da Konrul'u o yöntem için fazla eski. Android'de çağrının kendi 25 saniyesinin dolduğu anlamına da gelebilir. |
| `no_thumb` | O öğenin resmi yok. |
| `is_a_folder` | Bir klasörde `files.read` / `files.stream`. |
| `not_a_video`, `unsupported` | `quality: "preview"` ile `files.stream`: video olmayan bir dosya ya da bir telefon. |
| `not_found`, `not_shared`, `no_permission`, `exists`, `bad_name`, `into_itself` | Karşı cihazın kendi yanıtı. |

## Daha fazla örnek

### Windows (C#)

```csharp
using System.IO.Pipes;
using System.Text;

using var pipe = new NamedPipeClientStream(".", "airlink-api-" + Environment.UserName, PipeDirection.InOut);
pipe.Connect(2000);
var reader = new StreamReader(pipe, Encoding.UTF8);
var writer = new StreamWriter(pipe, new UTF8Encoding(false)) { AutoFlush = true };

writer.WriteLine("{\"id\":1,\"method\":\"hello\",\"params\":{\"name\":\"Uygulamam\",\"scopes\":{\"basic\":\"Raporları telefonunuza göndermek için\"}}}");
Console.WriteLine(reader.ReadLine());
```

### Dosya gönderip izlemek (Python)

```python
call(1, "subscribe")
phone = next(d for d in call(2, "devices")["result"] if d["platform"] == "android" and d["online"])
transfer = call(3, "send", {"device": phone["id"], "paths": ["/home/ben/foto.jpg"]})["result"]["transfer_id"]
while True:
    event = json.loads(f.readline())
    if event.get("event") == "transfer" and event["transfer"]["id"] == transfer:
        print(event["transfer"]["state"], event["transfer"]["bytes_done"])
        if event["transfer"]["state"] in ("done", "failed", "cancelled"):
            break
```

### Telefondaki bir şarkıyı çalmak (Kotlin, Media3)

```kotlin
val songs = JSONObject(call("""{"id":2,"method":"media.list","params":{"device":"$phoneId","kind":"audio"}}"""))
    .getJSONObject("result").getJSONArray("items")
val path = songs.getJSONObject(0).getString("path")
val url = JSONObject(call("""{"id":3,"method":"files.stream","params":{"device":"$phoneId","path":${JSONObject.quote(path)}}}"""))
    .getJSONObject("result").getString("url")
player.setMediaItem(MediaItem.fromUri(url))
player.prepare()
player.play()
```

## Sürümler

`status` ve `hello`, `api_version` döndürür. Ayrıca `features` döndürürler: adıyla denetlenebilen yetenekler listesi: `apps.relay` (`apps.*` yöntemleri), `apps.local` (bu cihazın kendisine `apps.*`), `files.search`, `files.stream.preview` (`quality: "preview"`), `files.relay` (`to` ile `files.copy` / `files.move`), `files.thumb.media` (videoların ve şarkıların `files.thumb`'ı), `paste` (`clip` ve `paste`). Her sürüm bir öncekine yalnızca ekleme yapar; eski bir sürüm için yazılmış uygulama, bir satırda aksi yazmadıkça çalışmaya devam eder.

| Sürüm | Eklenenler |
|---|---|
| 6 | Diğer uygulamalar `hello`'da her kapsam için gerekçe vermek zorunda (`scopes` bir nesne) ve yalnızca onları kullanabilir; `files.write` kapsamı (dosya değiştirmek `files` içindeydi); 30 gün izin; Ayarlar'da kapsamları kapatmak; betiklerin yollarından, Android uygulamalarının imzalarından tanınması; 60 gün kullanılmayınca düşen izinler; sınırlar (`outside_limits`); isteyen uygulamaya özel, kısa ömürlü `files.stream` adresleri; `undeclared`, `purpose_required`, `unknown_scope`. plyGround'un uygulamaları etkilenmez. plyGround uygulamaları arasında mesajlar: `apps.send`, `apps.has`, `apps.message` olayı. `files.search`. `files.stream`'in `quality: "preview"`'i. `to` ile `files.copy` / `files.move`, `files.copied` olayı. Videoların ve şarkıların `files.thumb`'ı ve `size`'ı; bilgisayarın `media.list`'inde videoların `duration`'ı. |
| 5 | `media.list`, `media.thumb`, `files.read`, `files.stream`, `received`; diğer uygulamalar (`hello`, kapsamlar, `access` olayı) |
| 4 | Linux ve Windows'ta API; başka bir cihazın dosyaları (`files.*`); `devices`'ta telefonlar |
| 3 | Yalnızca Android: plyGround'un uygulamaları için `send`, `transfers`, `cancel`, `devices` |

Bu yöntemlerin dayandığı Konrul cihazları arasındaki mesajlar [protocol.md](../protocol.md)'de anlatılır.
