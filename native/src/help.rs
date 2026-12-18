//! Single source of truth for the F1 help list: section, action, keys and
//! search synonyms. The UI and the search both read this table.

pub const SECTION_PICKER: &str = "Выбор файлов";
pub const SECTION_SERIES: &str = "Серии и срезы";
pub const SECTION_ZOOM: &str = "Масштаб и перемещение";
pub const SECTION_WC: &str = "Окна W/C";
pub const SECTION_MEASURE: &str = "Измерения";
pub const SECTION_GENERAL: &str = "Общее";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpEntry {
    pub section: &'static str,
    pub action: &'static str,
    pub keys: &'static str,
    pub keywords: &'static str,
}

pub const HELP_ENTRIES: &[HelpEntry] = &[
    // Выбор файлов
    HelpEntry {
        section: SECTION_PICKER,
        action: "Переместить выделение в списке",
        keys: "J / Вниз, K / Вверх",
        keywords: "выбор файлов папка список picker navigation выделение стрелки down up j k",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Открыть выбранный объект или отмеченный набор одной заявкой",
        keys: "Enter",
        keywords: "выбор файл zip архив папка открыть enter activate набор отмеченные несколько",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Отметить или снять отметку выбранного источника",
        keys: "Space",
        keywords: "выбор отметка отметить снять набор несколько пробел space mark",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Войти в выбранную папку, сохраняя отметки из разных каталогов",
        keys: "Ctrl+Enter",
        keywords: "выбор папка войти открыть enter ctrl+enter сохранить отметки несколько каталогов",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Снять все отметки",
        keys: "Delete",
        keywords: "выбор отметка отметки снять очистить все delete набор",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Открыть выбранный файл или ZIP",
        keys: "1",
        keywords: "выбор файл zip архив открыть one open file 1",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Открыть текущую папку как исследование",
        keys: "2",
        keywords: "выбор папка открыть folder текущая 2 two",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Подняться на уровень выше",
        keys: "Backspace",
        keywords: "выбор папка назад наверх up backspace",
    },
    HelpEntry {
        section: SECTION_PICKER,
        action: "Клик по квадрату отмечает источник; на строке Ctrl+клик переключает отметку, двойной клик открывает",
        keys: "Мышь",
        keywords: "мышь выбор файл папка квадрат чекбокс click клик ctrl+клик отметить отметка двойной double mouse",
    },
    // Серии и срезы
    HelpEntry {
        section: SECTION_SERIES,
        action: "Следующий срез (увеличить номер)",
        keys: "K / Вниз",
        keywords: "серия серии срезы следующий вперёд срез slice next k down",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Предыдущий срез (уменьшить номер)",
        keys: "J / Вверх",
        keywords: "серия серии срезы предыдущий назад срез slice previous j up",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Следующий срез колесом мыши",
        keys: "Колесо вверх",
        keywords: "мышь колесо срезы следующий wheel up scroll",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Предыдущий срез колесом мыши",
        keys: "Колесо вниз",
        keywords: "мышь колесо срезы предыдущий wheel down scroll",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Листать срезы перетаскиванием ЛКМ вверх — следующий, вниз — предыдущий",
        keys: "Тянуть ЛКМ",
        keywords: "мышь лкм левая кнопка перетаскивание листание срезы drag scroll left button primary тянуть вверх вниз",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Перейти на первый срез",
        keys: "Shift+G",
        keywords: "серия серии срезы начало начало серии начало срезов первый первый срез первый срез серии g shift+g переход jump first beginning start",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Перейти на последний срез (два G подряд)",
        keys: "gg",
        keywords: "серия серии срезы конец конец серии конец срезов последний последний срез последний срез серии g gg переход jump last end",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Следующая серия с первого среза (Ю)",
        keys: "Shift+.",
        keywords: "серия серии следующая next series shift+. shift period точка ю реконструкция",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Предыдущая серия с первого среза (Б)",
        keys: "Shift+,",
        keywords: "серия серии предыдущая previous series shift+, shift comma запятая б реконструкция",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Обе реконструкции: открыть общую папку и переключать серии по одной",
        keys: "2, затем Shift+. / Shift+,",
        keywords: "серия серии реконструкция реконструкции обе реконструкции общая папка следующая предыдущая с первого среза физические клавиши ю б shift+. shift+, series reconstruction одна серия",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Открыть временный список серий",
        keys: "S / клик по строке снимка, подписи или пустому месту",
        keywords: "серия серии список список серий временный каталог выбрать переключить s строка снимка подпись пустое место окно место цель мышь",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Список серий: переместить фокус без смены кадров",
        keys: "J / Вниз, K / Вверх",
        keywords: "серия серии список список серий временный фокус выбор j k стрелки вниз вверх прокрутка",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Список серий: открыть серию с фокусом в целевом месте",
        keys: "Enter / клик",
        keywords: "серия серии список список серий временный открыть выбрать enter клик мышь цель место окно назначить повтор",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Список серий: закрыть без изменений",
        keys: "Esc / клик по фону",
        keywords: "серия серии список список серий временный отмена закрыть esc фон",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Выбрать раскладку окон: 1 — одно, 2 — два рядом, 4 — сетка. Из MPR 1×1 выбор возвращает в 2D, Esc оставляет MPR",
        keys: "V, затем 1 / 2 / 4 или клик",
        keywords: "раскладка окна окно сетка одно два рядом выбор временный v 1 2 4 клик фон отмена",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Переключить фокус между видимыми окнами (H — назад, L — вперёд)",
        keys: "H / L",
        keywords: "фокус окно окна место сетка места видимые пустые h l циклически переключить раскрытие возврат",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Раскрыть активное окно или вернуть сетку",
        keys: "Enter / двойной клик ЛКМ по изображению",
        keywords: "раскрыть раскрытие вернуть вернуться сетка enter двойной клик лкм мышь фокус последнее",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Настройка ориентиров: принять показанный кадр и точку прицела",
        keys: "Enter / кнопка Принять",
        keywords: "связь синхронизация ориентир прицел кадр принять enter кнопка точка",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Настройка ориентиров: отменить и вернуть прежнее состояние",
        keys: "Esc / кнопка Отмена",
        keywords: "связь синхронизация ориентир отмена отменить esc кнопка вернуть прежнее состояние",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Настройка ориентиров: листать срезы текущего окна",
        keys: "J/K, колесо или ЛКМ; gg — последний срез, Shift+G — первый",
        keywords: "связь ориентир листать срезы текущее окно j k колесо лкм",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Настройка ориентиров: точно двигать снимок под прицел (шаг клавиатуры уменьшен вчетверо) и масштабировать от центра",
        keys: "Q+H/J/K/L, средняя/правая кнопка, Z+J/K, + / -",
        keywords: "связь ориентир сдвиг снимок прицел масштаб центр q+h q+j q+k q+l ctrl+h ctrl+j ctrl+k ctrl+l мышь z j k",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Связь окон: открыть временное меню связи",
        keys: "C / клик по значку цепочки",
        keywords: "связь синхронизация меню окна c клик подпись состояние разъединить ориентиры поправка",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Меню связи: задать/заменить ориентиры, разъединить, поправка, отмена. При наклоне до 5° меню показывает максимальный угол; Enter подтверждает приблизительную связь (≈)",
        keys: "J/K, Enter / клик, Esc",
        keywords: "связь меню ориентиры заменить задать разъединить отменить поправка j k enter клик esc",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Связь: общие J/K, колесо, ЛКМ, масштаб, сдвиг и W/C; при быстрой прокрутке возможен пропуск промежуточных кадров; вне диапазона — серый фон, ведёт покрывающая серия; если пусты все, прокрутите назад до ближайшего края",
        keys: "J/K, колесо, ЛКМ, Z, Space, W",
        keywords: "связь синхронизация общие срезы колесо лкм масштаб сдвиг w/c вне диапазона ведущая покрывающая серия",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Связь: править глубину только активного места (удерживайте Alt)",
        keys: "Alt+J/K, Alt+колесо, Alt+ЛКМ",
        keywords: "связь поправка глубина активное место alt удержание колесо лкм",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Связь: править сдвиг только активного места (удерживайте Alt)",
        keys: "Alt+Q+H/J/K/L (или Alt+Ctrl+H/J/K/L), Alt+средняя кнопка",
        keywords: "связь поправка сдвиг активное место alt ctrl h j k l средняя кнопка",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Связь: поправка активного места из меню (мышь и клавиатура)",
        keys: "меню связи: Поправка; J/K, колесо, ЛКМ, Q+H/J/K/L, средняя кнопка; Esc — готово",
        keywords: "связь поправка меню мышь клавиатура готово esc глубина сдвиг",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Связь: смена раскладки, серии участника или заполнение пустого места разрывают связь; парный MPR сохраняет связь",
        keys: "V, S, Tab, M",
        keywords: "связь разрыв разорвут разорвёт раскладка серия участник пустое место mpr v s tab m парный сохраняет",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Клик переводит фокус в окно под курсором, наведение не меняет фокус",
        keys: "Мышь",
        keywords: "мышь клик фокус окно место рамка наведение переход соседнее",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Колесо или начало жеста адресуют окно под указателем; захват не переходит к соседнему",
        keys: "Колесо / жест мыши",
        keywords: "колесо мышь жест окно место указатель захват соседнее граница наведение обращение адрес",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Проекция MPR: исходная, сагиттальная, корональная (Tab)",
        keys: "Tab",
        keywords: "mpr кт объём проекция аксиальная сагиттальная корональная срез tab переключить вид",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "MPR: три равные панели (исходная, сагиттальная, корональная); повтор — одна панель",
        keys: "M",
        keywords: "mpr кт объём панели колонки раскладка три панели одна панель m переключить вид",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Выбрать соседнюю панель MPR (H — левее, L — правее)",
        keys: "H / L",
        keywords: "mpr панели выбор соседняя панель h l фокус активная панель вне удержания r",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "MPR: перекрестье — показать или скрыть линии пересечений плоскостей",
        keys: "C",
        keywords: "mpr перекрестье линии пересечение видимость c скрыть показать крест",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "MPR: сдвинуть общую точку в плоскости активной панели (Shift+H/J/K/L)",
        keys: "Shift+H / Shift+J / Shift+K / Shift+L",
        keywords: "mpr точка сдвиг воксель плоскость активная панель shift+h shift+j shift+k shift+l удержание a",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "MPR: повернуть плоскости вокруг нормали активной панели (H — против часовой, L — по часовой), шаг 1°; A ускоряет удержание",
        keys: "R + H / R + L",
        keywords: "mpr поворот вращение наклон косая плоскость r h l повернуть плоскости против по часовой стрелке a удержание",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "MPR: сбросить поворот к базису серии (однократно)",
        keys: "Shift+R",
        keywords: "mpr сброс поворота ориентация базис серии shift+r reset наклон",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Из MPR в сетку: вернуться к исходному 2D активного окна",
        keys: "V / компактная кнопка 2D",
        keywords: "mpr сетка окно активное 2d возврат вернуть исходную исходная раскладка раскрытие место v мышь кнопка 2d владелец",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Парный MPR из связанной 1×2: Tab открывает две корональные панели, M — поправку активной даты с возвратом в пару",
        keys: "Tab / M",
        keywords: "парный парный mpr две даты корональные панели tab m поправка активная дата возврат пара связь 1×2",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Парный MPR: H/L или клик выбирают дату, C — перекрестье; в поправке H/L и клик выбирают панель",
        keys: "H / L, клик, C",
        keywords: "парный mpr фокус дата панель h l клик мышь перекрестье c поправка тройка",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Поправка в парном MPR: сдвинуть точку, повернуть или сбросить ориентацию активной даты",
        keys: "Shift+H/J/K/L, R+H/L, Shift+R; кнопки −1°, +1°, Сброс",
        keywords: "парный mpr поправка точка поворот вращение наклон сброс ориентация активная дата мышь кнопки r shift",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Из парного MPR в 2D: принять точки обеих дат и вернуть раскладку 1×2, связь, масштаб и W/C",
        keys: "V / кнопка 2D",
        keywords: "парный mpr 2d возврат вернуть точки обеих дат связь опоры масштаб wc раскладка 1×2 кнопка v",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Парный MPR: в связанной 2×2 не открывается — нужны раскладка 1×2 и привязка; Tab/M без связи работают с активной серией",
        keys: "Tab / M",
        keywords: "парный mpr 2×2 сетка ограничение связь раскладка 1×2 привязка независимый режим tab m",
    },
    HelpEntry {
        section: SECTION_SERIES,
        action: "Мышь в парном MPR: клик — дата или панель, колесо или проводка ЛКМ — прокрутка до края последней видимой даты, СКМ — общий сдвиг, ПКМ — масштаб, Alt+ЛКМ/СКМ — поправка, кнопки — проекция, поправка, поворот и 2D",
        keys: "Мышь / Alt",
        keywords: "парный mpr мышь клик колесо проводка лкм прокрутка скм пкм масштаб сдвиг alt поправка кнопка проекция поправка поворот 2d",
    },
    // Масштаб и перемещение
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Удерживая Z, приблизить изображение (якорь — центр)",
        keys: "Z + J / Вниз",
        keywords: "зум zoom масштаб приблизить увеличить zoom in z j down",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Удерживая Z, отдалить изображение (якорь — центр)",
        keys: "Z + K / Вверх",
        keywords: "зум zoom масштаб отдалить уменьшить zoom out z k up",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Приблизить без Z (удержание повторяется)",
        keys: "+ / =",
        keywords: "зум zoom масштаб приблизить zoom in плюс равно plus equals",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Отдалить без Z (удержание повторяется)",
        keys: "-",
        keywords: "зум zoom масштаб отдалить zoom out минус minus",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Сдвинуть изображение влево",
        keys: "Q+H или Ctrl+H",
        keywords: "панорамирование сдвиг pan move left ctrl h",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Сдвинуть изображение вниз",
        keys: "Q+J или Ctrl+J",
        keywords: "панорамирование сдвиг pan move down ctrl j",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Сдвинуть изображение вверх",
        keys: "Q+K или Ctrl+K",
        keywords: "панорамирование сдвиг pan move up ctrl k",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Сдвинуть изображение вправо",
        keys: "Q+L или Ctrl+L",
        keywords: "панорамирование сдвиг pan move right ctrl l",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Инверсия клавиатурного панорамирования Q+H/J/K/L (или Ctrl)",
        keys: "F12",
        keywords: "инверсия инвертировать панорамирование pan invert ctrl h j k l настройки f12",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Зум относительно курсора: вверх ближе, вниз дальше",
        keys: "Тянуть ПКМ",
        keywords: "мышь пкм правая кнопка zoom зум drag перетаскивание right mouse drag",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Средняя кнопка: тянет изображение за курсором",
        keys: "СКМ-перетаскивание",
        keywords: "мышь средняя кнопка pan панорамирование перемещение middle drag",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Вернуть вписывание и центр",
        keys: "Двойной клик СКМ",
        keywords: "вписывание сброс камеры fit reset центр middle double click двойной",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Вписать текущий срез в область просмотра и отцентрировать",
        keys: "Space",
        keywords: "вписать вписывание текущий срез fit центр сброс камеры space пробел",
    },
    HelpEntry {
        section: SECTION_ZOOM,
        action: "Шаг клавиатурного зума (1-10%, обычно 2%)",
        keys: "F12",
        keywords: "шаг зума настройки f12 zoom step процент масштаб",
    },
    // Окна W/C
    HelpEntry {
        section: SECTION_WC,
        action: "Окно 1 (название и W/C настраиваются по F2)",
        keys: "1",
        keywords: "окно w/c wc пресет window windows 1",
    },
    HelpEntry {
        section: SECTION_WC,
        action: "Окно 2 (название и W/C настраиваются по F2)",
        keys: "2",
        keywords: "окно w/c wc пресет window windows 2",
    },
    HelpEntry {
        section: SECTION_WC,
        action: "Окно 3 (название и W/C настраиваются по F2)",
        keys: "3",
        keywords: "окно w/c wc пресет window windows 3",
    },
    HelpEntry {
        section: SECTION_WC,
        action: "Окно 4 (название и W/C настраиваются по F2)",
        keys: "4",
        keywords: "окно w/c wc пресет window windows 4",
    },
    HelpEntry {
        section: SECTION_WC,
        action: "Настроить окна W/C — F2",
        keys: "F2",
        keywords: "настроить окна w/c wc названия ширина центр пресеты f2 windows edit",
    },
    HelpEntry {
        section: SECTION_WC,
        action: "Ручная коррекция W/C: зажать W и двигать мышь без кнопки",
        keys: "W + мышь",
        keywords: "мышь движение яркость контраст ширина центр window level w/c w ц зажать коррекция ручная без кнопки",
    },
    // Измерения
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Начать отрезок с первой точки (тянуть ЛКМ или H/J/K/L); повтор или Esc отменяет",
        keys: "Shift+D",
        keywords: "измерение измерения линейка отрезок длина мм ruler line measure shift+d начать отменить первая точка лкм тянуть",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Включить или убрать угол Кобба: две прямые по протяжкам ЛКМ (только меньший угол 0–90°, без переключения на тупой)",
        keys: "B",
        keywords: "измерение угол кобб кобба две прямые линии пластинки меньший 0–90 без переключения на тупой b протяжка лкм",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Включить или убрать перекрёстную линейку (две шкалы в мм)",
        keys: "D",
        keywords: "измерение измерения перекрёстная линейка шкала шкалы мм градусы d включить отменить",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Двигать центр перекрёстной линейки",
        keys: "H / J / K / L",
        keywords: "измерение перекрёстная линейка центр двигать влево вниз вверх вправо h j k l move",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Повернуть перекрёстную линейку на 1° вокруг центра",
        keys: "Shift+H / Shift+L",
        keywords: "измерение перекрёстная линейка поворот повернуть угол градус shift+h shift+l rotate",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Листать срезы, сохраняя временную перекрёстную линейку в серии",
        keys: "Shift+J / Shift+K",
        keywords: "измерение перекрёстная линейка листание срезы серия временная shift+j shift+k scroll slice",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Двигать выбранный конец отрезка или прямой Кобба; в эллипсе — центр или размеры",
        keys: "H / J / K / L",
        keywords: "измерение линейка отрезок кобб конец двигать влево вниз вверх вправо h j k l move end",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Начать или отменить эллипс со средней плотностью на показанной плоскости (на косой — по интерполированным HU)",
        keys: "E",
        keywords: "измерение эллипс плотность среднее hu e начать отменить плоскость косая интерполированные hu маска",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Пропорционально увеличить или уменьшить полуоси эллипса",
        keys: "+ / = / -",
        keywords: "измерение эллипс полуоси пропорционально размер плюс минус равно e",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Уменьшить или увеличить ширину эллипса",
        keys: "Shift+H / Shift+L",
        keywords: "измерение эллипс ширина полуось уменьшить увеличить shift+h shift+l",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Увеличить или уменьшить высоту эллипса",
        keys: "Shift+J / Shift+K",
        keywords: "измерение эллипс высота полуось увеличить уменьшить shift+j shift+k",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Двигать эллипс изнутри или менять полуось за маркер на оси",
        keys: "ЛКМ",
        keywords: "мышь лкм эллипс центр маркер ось тянуть drag move resize",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Выбрать показатели подписи эллипса: среднее, минимум, максимум, SD, площадь",
        keys: "F12",
        keywords: "измерение эллипс плотность показатели подпись среднее минимум максимум sd стандартное отклонение площадь f12",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Цвета измерений: отрезок, линейка, эллипс",
        keys: "F12",
        keywords: "измерение измерения цвет цвета rgb hex оттенок отрезок линейка эллипс настройки f12",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Скорости эллипса: смещение центра, изменение полуоси и пропорциональный шаг",
        keys: "F12",
        keywords: "измерение эллипс скорость шаг смещение центра полуось радиус диаметр пропорционально проценты настройки f12",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Переключить активный конец отрезка или прямой Кобба (Space)",
        keys: "Space",
        keywords: "измерение линейка отрезок кобб конец линия переключить space пробел shift+d",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Зафиксировать временное измерение на показанном кадре или плоскости MPR",
        keys: "Enter",
        keywords: "измерение линейка отрезок эллипс кобб зафиксировать оставить enter фиксация плоскость mpr косая",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Отменить временное измерение или выйти из инструмента",
        keys: "Esc / повтор инструмента",
        keywords: "измерение линейка отрезок эллипс кобб перекрёстная шкала отмена отменить выход esc escape повтор",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Удалить последнее зафиксированное измерение на показанной плоскости",
        keys: "Delete",
        keywords: "измерение измерения удалить последнее delete кадр плоскость mpr косая",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Двигать конец отрезка или прямой Кобба, либо задать новую линию протяжкой ЛКМ по изображению",
        keys: "Мышь",
        keywords: "мышь лкм маркер конец отрезок кобб измерение тянуть drag mouse",
    },
    HelpEntry {
        section: SECTION_MEASURE,
        action: "Удерживая Z, приблизить или отдалить относительно якоря инструмента",
        keys: "Z + J / K",
        keywords: "измерение зум zoom масштаб якорь инструмент z j k",
    },
    // Общее
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Показать или скрыть строку снимка (W/C и размер)",
        keys: "I",
        keywords: "информация строка снимка info показать скрыть i",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Скрывать курсор после 1 с бездействия над областью просмотра",
        keys: "F12: Интерфейс",
        keywords: "курсор указатель скрывать скрыть бездействие таймер интерфейс f12 cursor hide idle",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Открыть эту справку по управлению",
        keys: "F1",
        keywords: "справка помощь help f1 поиск управление",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Открыть настройки управления (прокрутка, зум, инверсия, показатели эллипса, цвета измерений, скрытие курсора)",
        keys: "F12",
        keywords: "настройки управление f12 прокрутка шаг зума инверсия показатели плотности эллипса скрытие курсора settings",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Вернуться к выбору исследования; камера сбрасывается",
        keys: "F5",
        keywords: "выбор исследование назад сменить f5 picker reset",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Отменить действие или закрыть диалог, не выходя из приложения",
        keys: "Esc",
        keywords: "закрыть отмена escape esc help settings",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Закрыть приложение средствами системы",
        keys: "Крестик окна или системное сочетание (обычно Alt+F4)",
        keywords: "закрыть выход приложение exit alt f4",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Ускорение удержаний клавишей A (Ф): интервал вдвое короче, минимум 4 мс",
        keys: "A",
        keywords: "клавиша a ф ускоритель ускорение повтор интервал быстрее hold acceleration accelerator",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Панорамирование клавиатурой; Ctrl имеет приоритет над Z",
        keys: "Ctrl",
        keywords: "модификатор ctrl панорамирование pan priority приоритет",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Блокирует клавиатурные жесты",
        keys: "Alt / Meta",
        keywords: "модификатор alt meta command блокировка block",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Последняя зажатая клавиша активна. Отпустите её для возврата к предыдущей.",
        keys: "J / K / Z / Ctrl",
        keywords: "удержание перекрытие возобновление repeat overlap hold last press зажатая",
    },
    HelpEntry {
        section: SECTION_GENERAL,
        action: "Закрыть справку",
        keys: "F1",
        keywords: "справка f1 help доступность ошибка импорт закрыть",
    },
];

fn normalized(text: &str) -> String {
    text.to_lowercase()
}

/// Empty query returns every entry in declared order. Tokens split on
/// whitespace are ANDed; punctuation such as `.` vs `,` stays significant.
pub fn filter(query: &str) -> Vec<&'static HelpEntry> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(normalized)
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return HELP_ENTRIES.iter().collect();
    }
    HELP_ENTRIES
        .iter()
        .filter(|entry| {
            let haystack = normalized(&format!(
                "{} {} {} {}",
                entry.section, entry.action, entry.keys, entry.keywords
            ));
            tokens.iter().all(|token| haystack.contains(token))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(query: &str) -> Vec<&'static str> {
        filter(query)
            .into_iter()
            .map(|entry| entry.action)
            .collect()
    }

    #[test]
    fn list_is_non_empty_and_grouped_in_the_expected_sections() {
        assert!(!HELP_ENTRIES.is_empty());
        for entry in HELP_ENTRIES {
            assert!(!entry.action.is_empty());
            assert!(!entry.keys.is_empty());
            assert!(!entry.keywords.is_empty());
            assert!(matches!(
                entry.section,
                SECTION_PICKER
                    | SECTION_SERIES
                    | SECTION_ZOOM
                    | SECTION_WC
                    | SECTION_MEASURE
                    | SECTION_GENERAL
            ));
        }
        for section in [
            SECTION_PICKER,
            SECTION_SERIES,
            SECTION_ZOOM,
            SECTION_WC,
            SECTION_MEASURE,
            SECTION_GENERAL,
        ] {
            assert!(
                HELP_ENTRIES.iter().any(|entry| entry.section == section),
                "{section}"
            );
        }
    }

    #[test]
    fn empty_or_whitespace_query_returns_all_entries() {
        assert_eq!(filter(""), HELP_ENTRIES.iter().collect::<Vec<_>>());
        assert_eq!(filter("   \t\n "), HELP_ENTRIES.iter().collect::<Vec<_>>());
    }

    #[test]
    fn required_queries_find_relevant_rows() {
        for query in [
            "серия",
            "серии",
            "реконструкция",
            "Shift+.",
            "зум",
            "zoom",
            "Ctrl J",
            "окно",
            "W/C",
            "F5",
        ] {
            assert!(!filter(query).is_empty(), "{query:?}");
        }

        let series = actions("серия");
        assert!(series
            .iter()
            .any(|action| action.contains("Следующий срез")));
        assert!(series
            .iter()
            .any(|action| action.contains("Предыдущий срез")));
        assert!(actions("серии")
            .iter()
            .any(|action| action.contains("Обе реконструкции")));
        assert!(actions("реконструкция")
            .iter()
            .any(|action| action.contains("Обе реконструкции")));
        assert!(actions("зум")
            .iter()
            .any(|action| action.contains("удерживая Z") || action.contains("Удерживая Z")));
        assert!(actions("zoom")
            .iter()
            .any(|action| action.contains("Удерживая Z")));
        assert!(actions("Ctrl J")
            .iter()
            .any(|action| action.contains("Сдвинуть изображение вниз")));
        for slot in 1..=4 {
            assert!(actions("окно")
                .iter()
                .any(|action| action.contains(&format!("Окно {slot}"))));
            assert!(actions("W/C")
                .iter()
                .any(|action| action.contains(&format!("Окно {slot}"))));
        }
        assert!(actions("F2")
            .iter()
            .any(|action| action.contains("Настроить окна")));
        assert!(actions("настроить окна")
            .iter()
            .any(|action| action.contains("Настроить окна")));
        assert!(actions("F5")
            .iter()
            .any(|action| action.contains("Вернуться к выбору")));
        for query in ["список серий", "временный список", "S", "Серии"]
        {
            assert!(!filter(query).is_empty(), "{query:?}");
        }
        assert!(actions("строка снимка").contains(&"Открыть временный список серий"));
        assert!(actions("подпись").contains(&"Открыть временный список серий"));
        assert!(actions("пустое место").contains(&"Открыть временный список серий"));
        assert!(actions("клик по фону").contains(&"Список серий: закрыть без изменений"));
        assert!(actions("чекбокс").iter().any(|a| a.contains("квадрату")));
        assert!(actions("список серий")
            .iter()
            .any(|action| action.contains("Открыть временный список серий")));
        assert!(actions("временный список")
            .iter()
            .any(|action| action.contains("переместить фокус без смены кадров")));
        assert!(actions("Список серий")
            .iter()
            .any(|action| action.contains("открыть серию с фокусом")));
        assert!(actions("Esc")
            .iter()
            .any(|action| action.contains("закрыть без изменений")));
        for (query, expected) in [
            ("Esc", "не выходя"),
            ("Alt+F4", "Закрыть приложение"),
            ("gg", "Настройка ориентиров"),
            ("Shift+G", "Настройка ориентиров"),
            ("прицел", "вчетверо"),
            ("Q+H", "влево"),
            ("Q+J", "Настройка ориентиров"),
            ("цепочки", "меню связи"),
            ("прокрутке", "промежуточных кадров"),
            ("серый фон", "ближайшего края"),
            ("наклоне", "приблизительную"),
            ("угол", "максимальный угол"),
        ] {
            assert!(actions(query)
                .iter()
                .any(|action| action.contains(expected)));
        }
        for query in ["ориентир", "связь", "прицел", "отмена"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Настройка ориентиров")),
                "{query:?}"
            );
        }
        for query in ["меню связи", "разъединить", "поправка", "Alt+J/K"]
        {
            assert!(
                actions(query).iter().any(|action| action.contains("Связь")),
                "{query:?}"
            );
        }
        assert!(actions("Alt+J/K")
            .iter()
            .any(|action| action.contains("глубину только активного")));
        assert!(actions("средняя кнопка")
            .iter()
            .any(|action| action.contains("сдвиг только активного")));
        assert!(actions("разорвут связь")
            .iter()
            .any(|action| action.contains("разрывают связь")));
        assert!(actions("V")
            .iter()
            .any(|action| action.contains("раскладку окон")));
        assert!(actions("MPR 1×1")
            .iter()
            .any(|action| action.contains("Esc оставляет MPR")));
        assert!(actions("раскладка окон")
            .iter()
            .any(|action| action.contains("раскладку окон")));
        assert!(actions("значок сетки").is_empty());
        assert!(actions("двойной клик ЛКМ")
            .iter()
            .any(|a| a.contains("Раскрыть активное окно")));
        assert!(actions("колесо вверх")
            .iter()
            .any(|a| a.contains("Следующий срез")));
        assert!(actions("колесо вниз")
            .iter()
            .any(|a| a.contains("Предыдущий срез")));
        assert!(actions("ЛКМ вверх")
            .iter()
            .any(|a| a.contains("вверх — следующий")));
        assert!(actions("фокус между окнами")
            .iter()
            .any(|action| action.contains("фокус между видимыми")));
        assert!(actions("раскрыть окно")
            .iter()
            .any(|action| action.contains("Раскрыть активное окно")));
        assert!(actions("рамка наведение")
            .iter()
            .any(|action| action.contains("наведение не меняет фокус")));
        assert!(actions("захват")
            .iter()
            .any(|action| action.contains("захват не переходит")));
        for query in ["Shift+D", "линейка", "отрезок", "мм"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("отрезок")),
                "{query:?}"
            );
        }
        for query in ["Кобб", "кобба", "угол кобба", "B", "меньший угол", "тупой"]
        {
            assert!(
                actions(query).iter().any(|action| action.contains("Кобба")),
                "{query:?}"
            );
        }
        assert!(
            actions("Кобб")
                .iter()
                .any(|action| action.contains("0–90°")
                    && action.contains("без переключения на тупой"))
        );
        assert!(actions("Delete")
            .iter()
            .any(|action| action.contains("Удалить последнее")));
        for query in [
            "показанной плоскости",
            "плоскость MPR",
            "интерполированным HU",
            "косая",
        ] {
            assert!(
                filter(query)
                    .iter()
                    .any(|entry| entry.action.contains("показанной плоскости")),
                "{query:?}"
            );
        }
        for query in ["E", "эллипс", "плотность", "HU"] {
            assert!(
                filter(query)
                    .iter()
                    .any(|entry| entry.action.contains("эллипс")),
                "{query:?}"
            );
        }
        assert!(actions("F12")
            .iter()
            .any(|action| action.contains("показатели эллипса")));
        for query in ["Tab", "MPR", "проекция", "сагиттальная"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Проекция MPR")),
                "{query:?}"
            );
        }
        for query in ["M", "панели", "раскладка", "колонки"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("три равные панели")),
                "{query:?}"
            );
        }
        for query in ["H / L", "соседняя панель", "активная панель"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("соседнюю панель MPR")),
                "{query:?}"
            );
        }
        for query in ["C", "перекрестье", "линии пересечений"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("MPR: перекрестье")),
                "{query:?}"
            );
        }
        for query in ["Shift+H", "точка MPR", "воксель", "плоскость панели"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("сдвинуть общую точку")),
                "{query:?}"
            );
        }
        for query in [
            "R + H",
            "поворот MPR",
            "вращение",
            "наклон",
            "косая плоскость",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("повернуть плоскости")),
                "{query:?}"
            );
        }
        for query in ["Shift+R", "сброс поворота", "базис серии", "ориентация MPR"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("сбросить поворот")),
                "{query:?}"
            );
        }
        for query in [
            "возврат из MPR",
            "2D",
            "кнопка 2D",
            "исходную сетку",
            "владелец",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Из MPR в сетку")),
                "{query:?}"
            );
        }
        for query in [
            "парный MPR",
            "две даты",
            "корональные панели",
            "поправка активной даты",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Парный MPR из связанной")),
                "{query:?}"
            );
        }
        for query in ["фокус дата", "выбирают дату", "выбирают панель", "клик"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Парный MPR: H/L")),
                "{query:?}"
            );
        }
        for query in [
            "поправка в парном",
            "поворот",
            "кнопки −1°",
            "сбросить ориентацию",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Поправка в парном MPR")),
                "{query:?}"
            );
        }
        for query in ["из парного MPR", "точки обеих дат", "опоры", "масштаб"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Из парного MPR в 2D")),
                "{query:?}"
            );
        }
        for query in ["2×2", "ограничение", "привязка", "независимый режим"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("в связанной 2×2 не открывается")),
                "{query:?}"
            );
        }
        for query in [
            "мышь",
            "Alt+ЛКМ",
            "общий сдвиг",
            "масштаб",
            "колесо",
            "проводка ЛКМ",
            "последней видимой даты",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Мышь в парном MPR")),
                "{query:?}"
            );
        }
        for query in ["цвета измерений", "цвет", "RGB", "оттенок"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Цвета измерений")),
                "{query:?}"
            );
        }
        for query in ["скорость эллипса", "полуось", "радиус", "диаметр"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Скорости эллипса")),
                "{query:?}"
            );
        }
        for query in ["D", "перекрёстная", "шкала", "поворот"] {
            assert!(
                filter(query)
                    .iter()
                    .any(|entry| entry.action.contains("перекрёстн")),
                "{query:?}"
            );
        }
        assert!(actions("Space")
            .iter()
            .any(|action| action.contains("активный конец")));
        for query in ["вписать", "вписывание", "Space", "пробел"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Вписать текущий срез")),
                "{query:?}"
            );
        }
        for query in ["курсор", "скрыть курсор", "бездействие", "Интерфейс"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Скрывать курсор")),
                "{query:?}"
            );
        }
        for query in ["zip", "архив", "ZIP"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("файл или ZIP")),
                "{query:?}"
            );
        }
        for query in ["отметка", "отметить", "набор", "Space", "пробел"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Отметить или снять отметку")),
                "{query:?}"
            );
        }
        for query in ["Ctrl+Enter", "войти в папку", "сохраняя отметки"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Войти в выбранную папку")),
                "{query:?}"
            );
        }
        for query in ["снять все", "снять отметки", "очистить"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Снять все отметки")),
                "{query:?}"
            );
        }
        assert!(actions("Ctrl+клик")
            .iter()
            .any(|action| action.contains("Ctrl+клик переключает отметку")));
        assert!(actions("ЛКМ")
            .iter()
            .any(|action| action.contains("перетаскиванием ЛКМ")));
        assert!(actions("drag")
            .iter()
            .any(|action| action.contains("перетаскиванием ЛКМ")));
        for query in ["начало", "первый", "Shift+G"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("первый срез")),
                "{query:?}"
            );
        }
        for query in ["конец", "последний", "gg"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("последний срез")),
                "{query:?}"
            );
        }
        assert!(actions("A")
            .iter()
            .any(|action| action.contains("Ускорение удержаний клавишей A")));
        assert!(!actions("Shift")
            .iter()
            .any(|action| action.contains("Ускорение удержаний")));
        for query in [
            "мышь",
            "движение",
            "яркость",
            "контраст",
            "ширина",
            "центр",
            "window level",
            "W/C",
            "W",
            "Ц",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Ручная коррекция W/C")),
                "{query:?}"
            );
        }
    }

    #[test]
    fn case_insensitive_cyrillic_and_english_queries_match_the_same_rows() {
        assert_eq!(actions("СЕРИЯ"), actions("серия"));
        assert_eq!(actions("Серия"), actions("серия"));
        assert_eq!(actions("РЕКОНСТРУКЦИЯ"), actions("реконструкция"));
        assert_eq!(actions("ZOOM"), actions("zoom"));
        assert_eq!(actions("ЗУМ"), actions("зум"));
        assert_eq!(actions("w/c"), actions("W/C"));
        assert_eq!(actions("ctrl j"), actions("Ctrl J"));
        assert_eq!(actions("  ctrl   j  "), actions("Ctrl J"));
    }

    #[test]
    fn period_and_comma_stay_distinct() {
        let dot = actions("Shift+.");
        let comma = actions("Shift+,");
        assert!(dot.iter().any(|action| action.contains("Следующая серия")));
        assert!(comma
            .iter()
            .any(|action| action.contains("Предыдущая серия")));
        assert!(!dot
            .iter()
            .any(|action| action.starts_with("Предыдущая серия с первого")));
        assert!(!comma
            .iter()
            .any(|action| action.starts_with("Следующая серия с первого")));
        assert_ne!(filter("Shift+."), filter("Shift+,"));
        assert!(filter("Shift+,")
            .iter()
            .any(|entry| entry.action.contains("Предыдущая серия")));
    }

    #[test]
    fn no_match_returns_empty_list() {
        assert!(filter("киви-нет-такого-сочетания").is_empty());
        assert!(filter("Ctrl+Q").is_empty());
    }
}
