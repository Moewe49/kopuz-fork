language-name = Русский
is_rtl = false

settings = Настройки
theme_editor = Редактор тем
appearance = Внешний вид
language = Язык
library = Библиотека
playlists = Плейлисты
playlist = Плейлист
playlist_create_failed = Не удалось создать плейлист: { $error }
playlist_create_unsupported = Этот трек нельзя сохранить на активном сервере.
album = Альбом
artist = Артист
home = Главная
search = Поиск
favorites = Избранное
radio = Радио
discover = Обзор
logs = Журналы
activity = Активность
general = Общие
music_directory = Папка с музыкой
service = Служба: { $name }
connected = ● Подключено
disconnected = ● Отключено
reconnect = Переподключить
remove = Удалить
add = Добавить
add_folder = Добавить папку
no_music_folders = Музыкальные папки не настроены
add_server = Добавить сервер
connect_to_lastfm = Подключиться к Last.fm
lastfm_connected = Подключено к Last.fm
server_details = Данные сервера
server_name = Имя сервера
server_url = Адрес сервера
choose_service = Выберите сервис
cancel = Отмена
login = Войти
logging_in = Вход в систему...
login_to_service = Вход в { $service }
username = Имя пользователя
password = Пароль
player_settings = Настройки плеера
discord_presence = Discord Presence
connectivity = Подключения
discord_presence_paused = Показать статус Discord на паузе
reduce_animations = Уменьшение анимаций
show_source_toggle = Показать переключатель источника
titlebar_mode = Строка заголовка
titlebar_custom = Пользовательский (рисует приложение)
titlebar_system = Системные украшения
titlebar_off = Без строки заголовка
volume = Громкость
local = Локально
server = Сервер
ytdlp = Загрузки

# UI Actions & Buttons
add_to_favorites = Добавить в избранное
remove_from_favorites = Удалить из избранного
add_to_queue = Добавить в очередь
play_next = Воспроизвести следующим
add_to_playlist = Добавить в плейлист
remove_from_playlist = Удалить из плейлиста
share_musicbrainz = Поделиться (MusicBrainz)
share_link_copied = Ссылка MusicBrainz скопирована
delete = Удалить
delete_song = Удалить песню
delete_album = Удалить альбом
delete_playlist = Удалить плейлист
delete_folder = Удалить папку
rename_playlist = Переименовать плейлист
rename_folder = Переименовать папку
add_all_to_queue = Добавить все в очередь
add_all_to_playlist = Добавить все в плейлист
select_all = Выбрать всё
select_all_tracks = Выбрать все треки
remove_from_cache = Удалить из кэша
create = Создать
save = Сохранить
enabled = АКТИВНО
disabled = ОТКЛЮЧЕНО
play = Воспроизвести
shuffle = Перемешать
# ------

# Navigation & Headers
tracks = Треки
albums = Альбомы
artists = Артисты
all_albums = Все альбомы
your_library = Ваша библиотека
listening_logs = История прослушиваний
browse_genres = Просмотр жанров
top_artists = Популярные исполнители
new_releases = Новые релизы

# Navigation Buttons
back_to_albums = Вернуться к альбомам
back_to_artists = Вернуться к исполнителям
back_to_playlists = Вернуться к плейлистам
back_to_browse = Вернуться к просмотру
back = Назад
back_to_previous = Вернуться
up_next = ДАЛЕЕ
lyrics = ТЕКСТ

# Player/Media
loading_lyrics = Загрузка текста...
lyrics_not_found = Текст не найден
no_previous_songs = Нет предыдущих песен
playlist_track_count = { $count } треков
music_playlist_count = Музыка • { $count } треков
showcase_song_count = { $count } песен

# Modal Titles
add_playlist = Добавить плейлист
create_new_playlist = Создать новый плейлист
playlist_name_placeholder = Название плейлиста
playlist_name_input = Название плейлиста
add_media_server = Добавить медиасервер
media_server = Медиасервер
media_servers = Медиасерверы
saved_servers = Сохранённые серверы
switch_to_server = Переключить
active_server = Активный
no_saved_servers = Нет сохранённых серверов
jellyfin = Jellyfin
subsonic = Subsonic
custom_manual = Нестандартные (ручное API)
server_name_optional = Имя сервера (опционально)
server_url_placeholder = http://localhost:8096
change = Изменить
heart_track_to_add = Отметьте ❤️ трек, чтобы добавить его в избранное.
heart_track_to_add_server = Отметьте ❤️ трек, чтобы добавить его в избранное и синхронизировать на сервер.

# Search & Placeholders
search_placeholder = Поиск артистов, альбомов или треков...
no_results_found = По запросу "{ $query }" ничего не найдено
listenbrainz_token_placeholder = Введите ваш токен ListenBrainz
lastfm_api_key_placeholder = Введите ваш API-ключ Last.fm
lastfm_api_secret_placeholder = Введите ваш API-секрет Last.fm

# Empty States
album_not_found = Альбом не найден
playlist_not_found = Плейлист не найден
no_playlists_found = Плейлисты не найдены
no_playlists_yet = Пока нет плейлистов. Добавьте песни из вашей библиотеки!
add_music_to_get_started = Добавьте музыку, чтобы начать

# Data Labels
title = Название
time = Время
genre = Жанр
plays = Прослушивания
track_count = { $count } треков
track_count_singular = 1 трек
songs = песен
min = мин

# Error Messages
invalid_server_url = Недопустимый URL сервера
username_and_password_required = Укажите имя пользователя и пароль
login_failed = Ошибка входа: { $error }
error_server_not_configured = Сервер не настроен или учётные данные отсутствуют
error_fetch_songs = Ошибка подгрузки треков альбома '{ $album_id }': { $error }
unsupported_provider = { $service } настроен, но эта страница ещё недоступна для этого провайдера
unsupported_provider_desc = Специфичные для провайдера { $service } возможности просмотра будут добавлены вместе с новой абстракцией сервера

# Additional Keys
no_genres_found = Жанры не найдены в вашей библиотеке.
jump_back_in = Продолжить слушать
by_artist = От
by_artist_full = { $artist }
start_listening = Начать прослушивание
listen_now = Слушать сейчас
no_albums_found = Альбомы не найдены в библиотеке.
no_favorites = Пока нет избранного.
no_tracks_found = Треки не найдены.
unknown_artist = Неизвестный исполнитель
unknown_album = Неизвестный альбом
unknown_title = Неизвестное название
unknown_genre = Неизвестно
most_played_local_tracks = Ваши самые прослушиваемые локальные треки.
no_tracks_in_library = В вашей библиотеке не найдено треков.
no_songs_here = Здесь нет песен.
syncing_with_server = Синхронизация с сервером...
yt_syncing_progress = Синхронизация — загружено { $count } треков
yt_synced_total = Синхронизировано { $count } понравившихся треков
refresh = Обновить
most_played_tracks = Ваши самые прослушиваемые треки.
no_more_songs = Больше нет песен в очереди
server_playlist = Плейлист сервера
folder_playlists = Плейлисты папок
folder_playlist = Папка
featured_album = Избранный альбом
minimize = Свернуть
maximize = Развернуть
close = Закрыть
shuffle_on = Перемешивание: Вкл
shuffle_off = Перемешивание: Выкл
repeat_off = Повтор: Выкл
repeat_queue = Повтор: Очередь
repeat_track = Повтор: Трек
rescan_library = Пересканировать библиотеку
refresh_music_library = Обновить музыкальную библиотеку
listenbrainz = ListenBrainz
lastfm = Last.fm
album_art_gradient = Градиент обложки
default_theme = По умолчанию
gruvbox_material = Gruvbox Material
gruvbox_classic = Gruvbox Classic
gruvbox_dark_soft = Gruvbox Dark Soft
dracula = Dracula
nord = Nord
catppuccin_mocha = Catppuccin Mocha
ef_night = Ef Night
ayu_dark = Ayu Dark
ayu_mirage = Ayu Mirage
vague = Vague
one_dark_pro = One Dark Pro
osmium = Osmium
kanagawa_dragon = Kanagawa Dragon
everforest = Everforest
rosepine = Rosé Pine
default_light = Default Light
catppuccin_latte = Catppuccin Latte
rosepine_dawn = Rosé Pine Dawn
everforest_light = Everforest Light
ayu_light = Ayu Light
one_light = One Light
gruvbox_light_soft = Gruvbox Light Soft

# Theme Editor
new_theme = Новая тема
theme_name = Имя темы
my_custom_theme = Моя пользовательская тема
theme_group_dynamic = Динамические
theme_group_dark = Тёмные
theme_group_light = Светлые
theme_group_custom = Нестандартные
colors = Цвета
preview = Предпросмотр
save_theme = Сохранить тему
track_title = Название трека

# Color Labels
bg = Фон
raised = Приподнятая поверхность
surface = Поверхность
text = Текст
text-muted = Текст (приглушенный)
accent = Акцент
accent-soft = Мягкий акцент
accent-alt = Альтернативный акцент
accent-deep = Глубокий акцент
highlight = Выделение
highlight-dark = Тёмное выделение
progress = Прогресс
danger = Опасно
equalizer = Эквалайзер
eq_preset = Пресет
eq_preamp = Преамп
eq_preamp_desc = Запас громкости перед кривой EQ
eq_graph_hint = Изменение полосы переключает пресет в Пользовательский.
eq_preset_flat = Ровно
eq_preset_bass_boost = Усиление баса
eq_preset_treble_boost = Усиление верхов
eq_preset_vocal_boost = Усиление вокала
eq_preset_loudness = Loudness
eq_preset_custom = Пользовательский
move_to_folder = Переместить в папку
no_folders_yet = Пока нет папок.
folder_name = Имя папки...
new_folder = Новая папка
remove_from_folder = Удалить из папки
back_behavior = Поведение кнопки «Назад»
back_behavior_rewind = ПЕРЕМОТКА → ПРЕДЫДУЩИЙ
back_behavior_always_prev = ВСЕГДА ПРЕДЫДУЩИЙ

ytdlp_title = Загрузки
ytdlp_subtitle = На базе yt-dlp
ytdlp_options = Настройки
ytdlp_url_placeholder = Ссылка YouTube, плейлист, канал...
ytdlp_download = Скачать
ytdlp_output_dir_placeholder = Папка для сохранения (по умолчанию папка с музыкой)
ytdlp_pick_folder = Выбрать папку
ytdlp_clear_history = Очистить историю
ytdlp_empty_state = Вставьте ссылку на YouTube, чтобы начать
ytdlp_section_embed = Встроить в файл
ytdlp_section_write = Сохранять отдельными файлами
ytdlp_section_postprocess = Постобработка
ytdlp_section_behavior = Поведение
ytdlp_embed_metadata = Встроить метаданные
ytdlp_embed_thumbnail = Встроить обложку
ytdlp_embed_chapters = Встроить главы
ytdlp_embed_subtitles = Встроить субтитры
ytdlp_embed_info_json = Встроить Info JSON
ytdlp_write_thumbnail = Сохранить обложку
ytdlp_write_description = Сохранить описание
ytdlp_write_info_json = Сохранить Info JSON
ytdlp_write_subtitles = Сохранить субтитры
ytdlp_write_auto_subtitles = Сохранять автосубтитры
ytdlp_write_comments = Сохранить комментарии
ytdlp_remove_sponsors = Удалить спонсоров
ytdlp_mark_sponsors = Отметить спонсоров как главы
ytdlp_split_chapters = Разделить по главам
ytdlp_crop_thumbnails = Обрезать обложку по центру
ytdlp_single_video = Только одиночное видео
ytdlp_write_xattrs = Записывать xattrs
ytdlp_no_mtime = Не изменять время файла (mtime)
ytdlp_unlimited = без ограничений
ytdlp_none = Нет
ytdlp_js_runtimes_tooltip = Если YouTube завершается с ошибками JS или captcha, укажите здесь JS-рантайм, например deno или node.
ytdlp_format_best_audio = Лучшее аудио
ytdlp_format_mp3 = MP3
ytdlp_format_flac = FLAC
ytdlp_format_wav = WAV
ytdlp_format_video = Видео (MP4)
ytdlp_status_downloading_eta = { $percent }%  { $speed }  осталось { $eta }
ytdlp_status_downloading = { $percent }%
ytdlp_status_processing = Обработка…
ytdlp_status_completed = Завершено
ytdlp_status_waiting = Ожидание…
ytdlp_error_not_found = yt-dlp не найден в PATH. Установите: https://github.com/yt-dlp/yt-dlp
ytdlp_error_ffmpeg_not_found = ffmpeg не найден в PATH. Установите его, чтобы постобработка yt-dlp работала.
ytdlp_error_start = Ошибка запуска yt-dlp: { $error }
ytdlp_error_exit = yt-dlp завершил работу: { $status }
ytdlp_error_duplicate_active = Этот URL уже скачивается.
ytdlp_error_output_not_directory = Путь вывода не является каталогом: { $path }
ytdlp_error_output_prepare = Не удалось подготовить каталог вывода: { $error }
ytdlp_error_output_not_writable = Каталог вывода недоступен для записи: { $path }

channel_mode = Режим канала
channel_mode_stereo = Стерео
channel_mode_mono = Моно
channel_mode_left_only = Только левый
channel_mode_right_only = Только правый
channel_mode_swap_left_right = Поменять Л/П

crossfade = Кроссфейд
crossfade_off = Выкл

continue_listening = Продолжить прослушивание
music = Музыка
made_for_you = Подобрано для вас
recently_added = Недавно добавленные
customize_home = Настроить главную
done_editing = Готово
reset_home = Сбросить
hide_section = Скрыть
show_section = Показать
move_up = Переместить вверх
move_down = Переместить вниз
home_section_hero = Главное
home_section_continue_listening = Продолжить прослушивание
home_section_listen_now = Слушать сейчас
home_section_top_artists = Топ исполнителей
home_section_new_releases = Новые релизы
home_section_made_for_you = Подобрано для вас
home_section_recently_added = Недавно добавленные
home_section_playlists = Плейлисты
home_section_for_you = For You
home_section_for_you_heavy_rotation = Часто слушаете
home_section_for_you_rediscover = Откройте заново
home_section_for_you_more_from = Ещё от { $artist }
home_section_for_you_genre = Ваша подборка: { $genre }
home_section_for_you_favorites = Из вашего избранного
menu_go_to_album = Перейти к альбому
menu_go_to_artist = Перейти к исполнителю
menu_song_radio = Запустить радио по песне
menu_song_radio_empty = No similar songs found
menu_song_radio_failed = Couldn't start song radio
menu_remove_from_queue = Remove from queue
playlist_remove_failed = Couldn't remove from playlist
menu_select = Выбрать
menu_new_playlist = Новый плейлист…
for_you_empty = Послушайте несколько песен, и здесь появятся ваши персональные рекомендации.
layout_cards = Карточки
layout_list = Список
listen_now_layout = Вид
ui_style = Стиль интерфейса
ui_normal = Обычный
ui_modern = Vaxry
player_bar_position = Положение панели плеера
position_bottom = Снизу
position_top = Сверху

metadata = Метаданные
artist_photo_source = Источник фото исполнителя
artist_photo = Фото исполнителя
album_cover = Обложка альбома
auto_fetch_covers = Автоматически загружать обложки альбомов
prefer_local_lyrics = Предпочитать локальные тексты (.lrc / встроенные, без онлайн-резерва)
cover_fetch_strategy = Стратегия загрузки обложек
musicbrainz_first = MusicBrainz сначала
lastfm_first = Last.fm сначала
musicbrainz_only = Только MusicBrainz
lastfm_only = Только Last.fm
remove_cover = Удалить обложку

# Radio Page
radio_filter_stations = Фильтр станций…
radio_subtitle = Слушайте прямые трансляции интернет-радио
radio_no_stations_match = Нет станций, соответствующих вашему запросу
radio_station_col = Станция
radio_description_col = Описание
radio_streams_col = Потоки
radio_play = Играть
radio_listen_moe_desc = Аниме и корейская поп-музыка, 24/7.
radio_j1_desc = Современные хиты и классические песни из Японии.
radio_doujinstyle_desc = Додзин-музыка, саундтреки к видеоиграм и многое другое.
radio_vocaloid_desc = Вокалоидные хиты из Японии. Мы играем все!
radio_asiadreamradio_desc = Сердце Джей-поп музыки - Джей-поп, Джей-рок, Джей-хип-хоп, Джей-джаз, классика.
radio_live_stream = Прямой эфир

auto_check_updates = Автоматически проверять обновления
update_available = Доступно обновление
update_banner_message = Доступна версия Kopuz { $version }.
view_release = Открыть релиз

volume_scroll_step = Шаг прокрутки громкости

# Radio Registries
radio_registry_url_placeholder = URL или локальный путь к index.json
add_radio_registry = Добавить Реестр Радио
radio_default_registry = Реестр по Умолчанию

radio_registry_empty_path = Путь к реестру не может быть пустым
radio_registry_exists = Реестр уже существует
radio_registry_import_failed = Не удалось импортировать реестр: { $error }
radio_registry_enable_failed = Не удалось включить реестр: { $error }
radio_registries_active = { $enabled_count }/{ $total } активно
radio_registries_empty = Реестры не настроены
offline_downloads = Офлайн-загрузки
download_quality = Качество загрузки
saving = Сохранение...
discover_more_loading = Загрузка…
discover_failed = Не удалось загрузить раздел Открытий: { $error }
discover_requires_ytmusic = Открытия доступны только когда YouTube Music — активный сервер.
discover_show_all = Показать все
yt_anon_playlists = Войдите в YouTube Music, чтобы увидеть плейлисты из библиотеки.
yt_anon_favorites = Войдите в YouTube Music, чтобы увидеть понравившиеся треки.

# Metadata Viewer / Editor
view_metadata = Просмотр метаданных
edit_metadata = Редактировать метаданные
edit = Редактировать
track_number = Трек №
disc_number = Диск №
duration = Длительность
sample_rate = Частота дискретизации
bitrate = Битрейт
musicbrainz_release = Релиз MusicBrainz
musicbrainz_recording = Запись MusicBrainz
musicbrainz_track = Трек MusicBrainz
path = Путь
add_photo = Добавить фото
change_photo = Изменить фото
remove_photo = Удалить фото
metadata_edit_warning = Пустые поля удаляют тег. Запись напрямую в файл — отменить нельзя.

# Spotify import + sleep timer
spotify_import_title = Импорт из Spotify
spotify_url_hint = Вставьте публичную ссылку на плейлист или альбом Spotify — импортируется полный список треков. Вход не нужен.
spotify_import_button = Импортировать в YouTube Music
spotify_fetching = Загрузка из Spotify…
spotify_matching = Поиск в YouTube Music — { $done } / { $total }
spotify_creating = Создание плейлиста в вашем аккаунте YouTube Music…
spotify_adding = Добавление треков — { $done } / { $total }
spotify_done = Импортировано { $matched } из { $total } треков. Плейлист теперь в вашей библиотеке YouTube Music.
spotify_unmatched = Не удалось сопоставить треков: { $count }
spotify_bad_url = Это не похоже на ссылку плейлиста или альбома Spotify.
spotify_needs_yt_login = Сначала войдите в YouTube Music — клонированный плейлист создаётся в вашем аккаунте YT Music.
spotify_import_from = Импорт из Spotify
sleep_timer = Таймер сна
sleep_timer_minutes = { $min } минут
sleep_timer_off = Выключить

# YT Music manual cookie auth
yt_auth_browser = Войти через браузер (автоматически, вход сохранится)
yt_auth_paste = Вставить cookies вручную
yt_auth_anonymous = Продолжить без входа (анонимно)
yt_anon_explainer = kopuz будет использовать YouTube Music без входа. Можно просматривать, искать и слушать — но любимые треки, плейлисты библиотеки и подписки/лайки недоступны.
yt_paste_step1 = Откройте music.youtube.com в браузере и войдите.
yt_paste_step2 = Нажмите F12 → вкладка «Сеть» → перезагрузите → кликните любой запрос music.youtube.com.
yt_paste_step3 = В заголовках запроса скопируйте полное значение Cookie и вставьте ниже.
yt_paste_firefox = Импорт из Firefox
yt_paste_firefox_hint = Читает вашу сессию YouTube напрямую из Firefox/LibreWolf.
yt_paste_invalid = YouTube отклонил эти cookies — скопируйте полный заголовок Cookie из вкладки music.youtube.com, где выполнен вход.
yt_manual_session_expired = Сессия YouTube Music истекла. Вставьте свежие cookies: Настройки → Медиасерверы → заново добавьте YouTube Music.

# SoundCloud search
soundcloud_searching = Поиск…
soundcloud_search_for = Искать «{ $query }» на SoundCloud
soundcloud_download = Скачать через yt-dlp

# SoundCloud view + unified search
soundcloud_hint = Введите запрос выше, чтобы искать на SoundCloud.
soundcloud_needs_ytdlp = Для поиска в SoundCloud нужен установленный yt-dlp.
no_results = Ничего не найдено

# Toast
added_to_playlist_toast = Добавлено в «{ $name }»

# YT auto-refresh
yt_auto_refresh_label = Оставаться в системе автоматически — читает cookies из браузера с входом при запуске (держите YouTube открытым в Firefox; без F12).

# YT OAuth device-code sign-in
yt_auth_oauth = Sign in with Google (recommended — stays signed in, no browser needed)
yt_oauth_explainer = Sign in once in your browser. kopuz then keeps you signed in automatically with no browser kept open and no cookies to re-paste — ideal for low-resource background playback.
yt_oauth_button = Sign in with Google
yt_oauth_enter_code = Open the page and enter this code:
yt_oauth_waiting = Waiting for you to authorize…
yt_oauth_done = Signed in! Click Save to finish.
yt_oauth_timeout = The sign-in code expired — start again.
yt_oauth_required = Please sign in with Google first.

download_song = Download

# Delete playlist
delete_playlist_confirm = Permanently delete “{ $name }”? This cannot be undone.

# YT OAuth client setup
yt_oauth_setup_title = One-time setup: your own Google OAuth client
yt_oauth_setup_step1 = Open the link below, create a project, and enable “YouTube Data API v3”.
yt_oauth_setup_step2 = Credentials → Create credentials → OAuth client ID → type “TVs and Limited Input devices”.
yt_oauth_setup_step3 = On the OAuth consent screen, add your Google account under “Test users”.
yt_oauth_setup_step4 = Paste the Client ID and Client secret below — you only do this once.
yt_oauth_need_creds = Enter your Client ID and Client secret above first.
yt_oauth_full_guide = Open the full step-by-step guide

# YT managed-browser login modal
yt_login_title = Sign in to YouTube Music
yt_login_body = A browser window has opened. Sign in to your YouTube account there, then click Done — kopuz will grab the session and keep you signed in automatically from now on.
yt_login_done = Done — I have signed in
yt_login_not_done = Not signed in yet — please finish signing in in the browser window, then click Done again.

autoradio_setting = Autoplay radio when the queue ends

# Added to close the parity gap with en.ftl (see scripts/check_locales.nu).
choose_folder = Выбрать…
discord_test = Проверить подключение к Discord
discord_test_button = Отправить тест
download_all_offline = Скачать всё для офлайн-прослушивания
download_folder = Папка загрузок
onboarding_title = Добро пожаловать в Kopuz
onboarding_subtitle = Два способа наполнить его музыкой:
onboarding_local_title = Локальная папка с музыкой
onboarding_local_desc = Укажите Kopuz папку с аудиофайлами, чтобы просматривать и слушать их.
onboarding_stream_title = YouTube Music или сервер
onboarding_stream_desc = Подключите YouTube Music (или Jellyfin / Subsonic), чтобы слушать и скачивать.
onboarding_open_settings = Открыть настройки
onboarding_later = Может быть позже
premium_downloads = Premium-загрузки (256 кбит/с)
premium_downloads_hint = Входит в аккаунт, чтобы получать AAC 256 кбит/с. Помогает только аккаунтам YouTube Premium; при высокой нагрузке изредка может вызвать проверку на бота. Выключено = анонимные 128 кбит/с.
remove_downloads = Удалить загрузки
reset_to_default = Сбросить по умолчанию
search_elsewhere = В { $source } ничего — в других источниках есть:

# Delete confirmations and add-to-playlist feedback.
delete_album_confirm = Permanently delete “{ $name }” and its files from disk? This cannot be undone.
delete_album_failed = Could not delete { $count } file(s); they were kept in your library.
delete_saved_server = Delete Saved Server
delete_saved_server_confirm = Remove “{ $name }” from your saved servers?
playlist_tracks_added = Added { $count } tracks to { $playlist }
playlist_add_failed = Could not add to the playlist: { $error }

# --- port/audio ---
show_quality_column = Show quality column
library_column_quality = Quality
bit_depth = Bit depth
audio_format = Format
show_audio_quality = Show audio quality
replay_gain = Volume normalization
replay_gain_mode_off = Off
replay_gain_mode_track = Track
replay_gain_mode_album = Album
replay_gain_mode_auto = Auto
replay_gain_prevent_clipping = Prevent clipping
replay_gain_preamp = Pre-amp
replay_gain_fallback = Default gain
# --- port/player ---
sleep_timer_end_of_track = End of track
sleep_timer_end_of_chapter = Конец главы
sleep_timer_left = Sleeping in { $minutes } min
listening_week = 7 дней
listening_month = 30 дней
listening_year = Год
listening_all_time = За всё время
listening_plays = Прослушиваний: { $count }
listening_hours = Часов: { $hours }
listening_top_artists = Топ исполнителей
listening_top_albums = Топ альбомов
listening_top_tracks = Top tracks
listening_stats_empty = No plays recorded yet. Stats start filling from your next listen and stay on this device.
listening_tab_stats = Stats
listening_tab_most_played = Most played
# --- port/sidebar ---
playlist_track_added = Added { $count } track to { $playlist }
playlist_track_already_holds = { $playlist } already contains this track
playlist_already_holds = { $playlist } already contains all of these tracks
playlist_tracks_skipped = ({ $count } already in the playlist)
show_sidebar_playlists = Show playlists in sidebar
sidebar_playlist_covers = Show playlist covers in sidebar
# --- port/mixes ---
mix_daily = Микс дня
mix_new_artists = Новое для вас
mix_genre = Микс: { $genre }
refresh_mixes = Refresh mixes
mixes_loading = Building your mixes…
mixes_empty_hint = Like or play a few songs to get mixes made for you.
mixes_failed = Could not build your mixes right now. Check your connection and try again.
# --- port/lyrics ---
lyrics_failed = Couldn't load lyrics: { $reason }
lyrics_failed_offline = no connection to the lyrics source
lyrics_failed_timeout = the lyrics source took too long to answer
lyrics_failed_auth = the music server refused the request (sign in again?)
lyrics_failed_http = the lyrics source answered with an error ({ $status })
lyrics_failed_parse = the lyrics source sent data that could not be read
lyrics_offset = Lyrics offset
lyrics_offset_description = Positive values show lyrics later, negative earlier. Applies to all tracks; use the - / + buttons in the lyrics view to adjust a single track.
lyrics_offset_earlier = Lyrics earlier
lyrics_offset_later = Lyrics later
lyrics_offset_reset = Reset this track's offset
lyrics_offset_reset_all = Reset
lyrics_offset_clear_tracks = Clear per-track offsets ({ $count })
prefer_word_synced_lyrics = Look for word-synced lyrics
prefer_word_synced_lyrics_description = Keeps searching an online source (NetEase Cloud Music) for lyrics timed per word, even when line-timed lyrics were found. Uses more network requests and sends the title and artist to music.163.com. Ignored when "Prefer local lyrics" is on.
romanize_lyrics = Romanize lyrics
romanize_lyrics_description = Shows a Latin reading under lines in Korean, Japanese kana, Chinese and other scripts. Japanese kanji is not read.
# --- port/libui ---
library_read_failed = { $entity } could not be loaded
retry = Retry
# --- network banner ---
offline_banner_message = No internet connection — switched to offline mode
online_banner_message = Back online — switched to server mode
offline_banner_keep_server = Keep server mode

# --- lyrics picker ---
lyrics_picker_not_found = No lyrics found
lyrics_picker_find = Find lyrics
lyrics_picker_wrong = Wrong lyrics? Find others
lyrics_picker_reset = Reset to automatic lyrics
lyrics_picker_title = Find lyrics
lyrics_picker_artist = Artist
lyrics_picker_track = Title
lyrics_picker_search = Search
lyrics_picker_searching = Searching…
lyrics_picker_no_results = No lyrics found for this search. Try a different spelling or paste the lyrics below.
lyrics_picker_synced = Synced
lyrics_picker_text = Text
lyrics_picker_paste = Paste lyrics
lyrics_picker_paste_placeholder = Paste lyrics here, plain text or LRC with [mm:ss.xx] timestamps
lyrics_picker_paste_empty = Nothing to save: the text is empty
lyrics_picker_load_file = Load .lrc file
lyrics_picker_save = Save
lyrics_picker_close = Close
lyrics_picker_save_failed = Could not save the lyrics: { $error }

# Account profiles
profile_switcher_label = Switch account
profile_menu_title = Profiles
profile_add_account = Add account
profile_manage = Manage profiles
profile_local_only = Local only (no YouTube account)
profile_switching = Switching profile…
profile_switch_failed = Could not switch profile: { $error }
profile_add_failed = Could not add the account: { $error }
profile_already_added = This account is already a profile.
profile_signin_cancelled = Sign-in cancelled
profile_default_name = Default
profile_rename = Rename
profile_name_label = Profile name
profile_new_local = New local profile
profile_link_youtube = Link YouTube account
profile_delete = Delete profile
profile_delete_confirm = Delete "{ $name }" with its favourites, playlists and listening history? This cannot be undone.
profile_delete_active = Switch to another profile before deleting this one.
profile_settings_title = Profiles
profile_signed_in_as = Signed in as { $name }

# Untranslated (English fallback)
profile_add_hint = Sign in with the Google account you want to add. The session of your current account is not reused.
profile_add_signin = Sign in with Google
profile_add_waiting = Waiting for sign-in…
profile_add_paste = Or paste a cookie header
profile_add_paste_button = Add
profile_settings_unavailable = Profiles are unavailable right now (the profile list could not be read), so this app runs in single-profile mode.
profile_active_badge = Active
profile_switch_to = Switch to
profile_name_empty = The name cannot be empty.
profile_action_failed = Could not change the profile: { $error }
profile_busy = Please wait until the profile switch has finished.

# Player controls (accessible labels)
player_previous = Предыдущий
player_pause = Пауза
player_next = Следующий
player_fullscreen = На весь экран
deselect_all_tracks = Снять выбор со всех треков
select_track = Выбрать трек
deselect_track = Снять выбор с трека

playlist_more = Дополнительные действия
shuffle_play = Перемешать
change_playlist_cover = Изменить обложку
duplicate_playlist = Дублировать
download_playlist = Скачать для офлайн-доступа
playlist_is_empty = Этот плейлист пуст.
playlist_load_failed = Не удалось загрузить плейлист: { $error }
playlist_playing_next = Далее: { $count } из этого плейлиста
playlist_added_to_queue = Добавлено в очередь: { $count } из этого плейлиста
playlist_copy_name = { $name } (копия)
playlist_copied = Создан «{ $name }».
playlist_copy_skipped = Пропущено (только сервер): { $count }
delete_playlist_server_note = Он также удалится из вашего аккаунта { $service }.
playlist_deleted = «{ $name }» удалён.
mixed_playlists = Смешанные плейлисты
mixed_playlist_hint = Содержит треки из SoundCloud
added_as_youtube_match = Добавлен как его версия YouTube Music, поэтому он синхронизируется с вашим аккаунтом.

# Round 14 (player features)
gapless = Воспроизведение без пауз
close_to_tray = Скрывать в системный трей
close_to_tray_linux_hint = Нужен системный трей (AppIndicator). В GNOME установите расширение «AppIndicator», иначе скрытое окно нельзя будет вернуть.
mini_player_on_top = Мини-плеер всегда поверх окон
hardware_acceleration = Аппаратное ускорение
hardware_acceleration_hint = Выкл.: примерно на 200 МБ меньше памяти, но выше нагрузка на процессор, пока интерфейс движется. Вступит в силу после перезапуска kopuz.
mini_player = Мини-плеер
mini_player_expand = Открыть главное окно
tray_show_hide = Показать / скрыть окно
tray_quit = Выход
prefer_explicit = Предпочитать явные версии
prefer_explicit_description = YouTube Music: если трек или альбом существует и в явной, и в чистой (без цензуры) версии, выбирайте явную. Отключите, чтобы отдавать предпочтение чистой версии.
smart_playlists = Умные плейлисты
new_smart_playlist = Новый умный плейлист
edit_smart_playlist = Изменить умный плейлист
smart_empty_hint = Умные плейлисты заполняются сами по правилам, например «не слушалось 30 дней».
smart_name = Название
smart_name_placeholder = например, Забытые избранные
smart_match = Условие
smart_match_all = все правила
smart_match_any = любое из правил
smart_no_rules = Прав пока нет: подходят все треки.
smart_add_rule = Добавить правило
smart_remove_rule = Удалить правило
smart_sort_by = Сортировать по
smart_limit = Лимит
smart_limit_none = Без лимита
smart_value_placeholder = Значение
smart_days = дней
smart_preview_count = Подходит { $count } треков
smart_preview_loading = Вычисление…
smart_no_matches = Ни один трек не подходит под этот умный плейлист.
smart_unsupported_source = Умные плейлисты работают с локальными библиотеками и Jellyfin/Subsonic, но не в режиме YouTube Music.
smart_error_name = Введите название.
smart_error_incomplete = Ещё у { $count } правил(а) не задано значение.
smart_error_limit = Лимит должен быть целым числом не меньше 1.
smart_summary = { $mode } · правил: { $count }
smart_summary_all = Все
smart_summary_any = Любое
smart_favorite_yes = В избранном
smart_favorite_no = Не в избранном
smart_rule_title = Название
smart_rule_artist = Артист
smart_rule_album = Альбом
smart_rule_genre = Жанр
smart_rule_format = Формат
smart_rule_year = Год
smart_rule_duration = Длительность (m:ss)
smart_rule_play_count = Количество прослушиваний
smart_rule_skip_count = Количество пропусков
smart_rule_played_within = Прослушан за последние
smart_rule_not_played_for = Не прослушивался
smart_rule_favorite = Избранный
smart_op_contains = содержит
smart_op_not_contains = не содержит
smart_op_is = есть
smart_op_is_not = нет
smart_op_starts_with = начинается с
smart_op_eq = равно
smart_op_not_eq = не равно
smart_op_at_least = не меньше
smart_op_at_most = не больше
smart_sort_random = Случайный порядок
smart_sort_title = Название
smart_sort_artist = Артист
smart_sort_album = Альбом
smart_sort_year_desc = Год (сначала новые)
smart_sort_most_played = Чаще всего прослушиваемые
smart_sort_least_played = Реже всего прослушиваемые
smart_sort_recently_played = Недавно прослушанные
smart_sort_longest_unplayed = Давно не прослушивавшиеся
smart_sort_none = Порядок из библиотеки

spoken-section-title = Подкасты и аудиокниги
spoken-speed = Скорость воспроизведения по умолчанию
spoken-skip-back = Перемотать назад
spoken-skip-forward = Перемотать вперёд
spoken-smart-rewind = Умная перемотка после паузы
spoken-auto-delete = Удалять загрузки после прослушивания
spoken-auto-delete-grace = Задержка перед удалением
spoken-refresh-interval = Обновлять фиды каждые
spoken-refresh-manual = Только ручное обновление
spoken-max-episodes = Эпизодов на подкаст
spoken-audiobook-folders = Папки аудиокниг
spoken-no-audiobook-folders = Папки аудиокниг не добавлены
spoken-download-dir = Папка загрузок подкастов
spoken-unit-seconds = с
spoken-unit-hours = ч

# Podcasts (SP-U1 / SP-U2)
podcasts-title = Подкасты
podcasts-add = Добавить подкаст
podcasts-add-placeholder = URL фида (https://…)
podcasts-adding = Добавление…
podcasts-import-opml = Импортировать OPML
podcasts-export-opml = Экспортировать OPML
podcasts-refresh-all = Обновить все
podcasts-refreshing = Обновление: { $done } / { $total }…
podcasts-importing = Импорт: { $done } / { $total }…
podcasts-empty = Пока нет подкастов. Вставьте URL фида выше, чтобы подписаться.
podcasts-not-ready = Данные подкастов ещё загружаются.
podcasts-already-subscribed = Вы уже подписаны на этот подкаст.
podcasts-refresh-done = Подкасты обновлены
podcasts-refresh-failed = Не удалось обновить { $count } подкаст(ов)
podcasts-import-result = Импортировано подкастов: { $added }, пропущено: { $skipped }
podcasts-import-error = Не удалось прочитать OPML-файл
podcasts-export-done = Экспортировано подкастов: { $count }
podcasts-export-error = Не удалось записать OPML-файл
podcast-error-invalid-url = Это не корректный адрес фида. Используйте ссылку http(s).
podcast-error-not-a-feed = Этот адрес не ведёт к ленте подкаста.
podcast-error-fetch = Не удалось загрузить фид. Проверьте адрес и подключение.
podcast-error-too-large = Фид слишком большой.
podcast-new-count = { $count } новых
podcast-refresh = Обновить
podcast-not-found = Этого подкаста нет среди ваших подписок.
podcast-no-episodes = Пока нет эпизодов.
podcast-play = Воспроизвести
podcast-status-new = Новый
podcast-status-played = Прослушан
podcast-time-left = осталось { $time }
podcast-mark-played = Отметить как прослушанный
podcast-mark-unplayed = Отметить как непрослушанный
podcast-download = Скачать
podcast-downloading = Загрузка: { $percent }%
podcast-remove-download = Удалить загрузку
podcast-download-failed = Не удалось скачать
podcast-unsubscribe = Отписаться
podcast-unsubscribe-confirm = Отписаться от «{ $title }»? Эпизоды, прогресс и загрузки будут удалены.

# Player bar for podcasts and audiobooks (SP-U4)
spoken-speed-chip = Скорость воспроизведения
spoken-chapters = Главы
spoken-chapter-prev = Предыдущая глава
spoken-chapter-next = Следующая глава
audiobook-chapter-n = Глава { $n }

# Audiobooks (SP-U3)
audiobooks-title = Аудиокниги
audiobooks-empty = Пока нет аудиокниг. Добавьте папку с аудиокнигами в настройках в разделе «Подкасты и аудиокниги» > «Папки аудиокниг».
audiobooks-none-found = В папках аудиокниг ничего не найдено.
audiobooks-open-settings = Открыть настройки
audiobooks-rescan = Пересканировать
audiobooks-scanning = Сканирование…
audiobook-not-found = Эта аудиокнига больше не в вашей библиотеке.
audiobook-start = Начать прослушивание
audiobook-play-again = Прослушать заново
audiobook-resume = Продолжить с { $time } · { $chapter }
audiobook-time-left = осталось { $time }
audiobook-finished = Прослушана
audiobook-mark-finished = Отметить как прослушанную
audiobook-reset = Сбросить прогресс
audiobook-no-chapters = В этой книге нет файлов для воспроизведения.
playback_retry = Повторить
yt_signin_auto_browser = Мы откроем ваш браузер ({ $browser }) в отдельном окне. Войдите там, затем вернитесь и нажмите «Готово» — больше ничего настраивать не нужно.
yt_signin_other_browser = Использовать другой браузер
yt_signin_other_methods = Другие способы входа
yt_signin_no_browser = Поддерживаемый браузер не найден. Установите Microsoft Edge, Chrome, Brave или Vivaldi — или выберите другой способ входа ниже.
yt_signin_save_hint = Нажмите «Сохранить» ниже, чтобы начать.
search_start_typing = Введите название песни, альбома, исполнителя или плейлиста в поле поиска выше.
search_loading = Поиск…

skip_non_music = Пропускать немузыкальные фрагменты клипов (вступления, сценки — данные: SponsorBlock)
ytdlp_skip_non_music = Вырезать немузыкальные фрагменты (вступления, сценки)
