//! Single source of truth for the F1 help list: topic, section, action,
//! keys and search synonyms. The UI and the search both read this table.

use std::fmt;

// Topic headings for task navigation. Sections are smaller group headings
// inside a topic. Every entry belongs to exactly one topic; the UI must not
// keep a second copy of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HelpTopic {
    Opening,
    Viewing,
    WindowsLink,
    Mpr,
    Measurement,
    Settings,
}

impl HelpTopic {
    pub const ALL: [Self; 6] = [
        Self::Opening,
        Self::Viewing,
        Self::WindowsLink,
        Self::Mpr,
        Self::Measurement,
        Self::Settings,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Opening => "Открытие",
            Self::Viewing => "Просмотр",
            Self::WindowsLink => "Окна и связь",
            Self::Mpr => "MPR",
            Self::Measurement => "Измерения",
            Self::Settings => "Настройки",
        }
    }
}

impl fmt::Display for HelpTopic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.title())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HelpEntry {
    pub topic: HelpTopic,
    pub section: &'static str,
    pub action: &'static str,
    pub keys: &'static str,
    pub keywords: &'static str,
}

pub const HELP_ENTRIES: &[HelpEntry] = &[
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Переместить выделение в списке",
        keys: "J / Вниз, K / Вверх",
        keywords: "выбор файлов папка список picker navigation выделение стрелки down up j k",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Открыть выбранный объект или отмеченный набор одной заявкой",
        keys: "Enter",
        keywords: "выбор файл zip архив папка открыть enter activate набор отмеченные несколько",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Отметить или снять отметку выбранного источника",
        keys: "Space",
        keywords: "выбор отметка отметить снять набор несколько пробел space mark",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Войти в выбранную папку, сохраняя отметки из разных каталогов",
        keys: "Ctrl+Enter",
        keywords: "выбор папка войти открыть enter ctrl+enter сохранить отметки несколько каталогов",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Снять все отметки",
        keys: "Delete",
        keywords: "выбор отметка отметки снять очистить все delete набор",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Открыть выбранный файл или ZIP",
        keys: "1",
        keywords: "выбор файл zip архив открыть one open file 1",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Папки и архивы ZIP: сначала недавно изменённые, затем более старые",
        keys: "—",
        keywords: "выбор фильтр список папки zip архивы файлы скрыть регистр сортировка новые сверху дата изменения",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Рабочая папка",
        action: "Сделать текущую папку рабочей",
        keys: "Ctrl+D",
        keywords: "рабочая папка текущая сохранить workdir запуск старт выбор",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Рабочая папка",
        action: "Сбросить рабочую папку",
        keys: "Ctrl+Shift+D",
        keywords: "рабочая папка сбросить удалить workdir",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Открыть текущую папку как исследование",
        keys: "2",
        keywords: "выбор папка открыть folder текущая 2 two",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Подняться на уровень выше",
        keys: "Backspace",
        keywords: "выбор папка назад наверх up backspace",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "После ошибки чтения вернуться в последнюю доступную папку",
        keys: "Ctrl+Backspace",
        keywords: "выбор папка назад ошибка доступа back",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Клик по квадрату меняет отметку. Квадрат виден при наведении, выборе или отметке",
        keys: "Клик по квадрату",
        keywords: "мышь выбор файл папка квадрат чекбокс click клик отметить отметка mouse",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Ctrl+клик переключает отметку на строке",
        keys: "Ctrl+клик",
        keywords: "мышь выбор файл папка строка ctrl+клик переключить отметка набор несколько mark mouse",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Двойной клик открывает строку",
        keys: "Двойной клик",
        keywords: "мышь выбор файл папка строка двойной double click открыть mouse",
    },
    HelpEntry {
        topic: HelpTopic::Opening,
        section: "Выбор файлов",
        action: "Вернуться к выбору и обновить список папок и ZIP (камера сбрасывается)",
        keys: "F5",
        keywords: "выбор исследование назад сменить f5 picker reset",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Следующий срез (увеличить номер)",
        keys: "K / Вниз",
        keywords: "серия серии срезы следующий вперёд срез slice next k down",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Предыдущий срез (уменьшить номер)",
        keys: "J / Вверх",
        keywords: "серия серии срезы предыдущий назад срез slice previous j up",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Следующий срез колесом мыши",
        keys: "Колесо вверх",
        keywords: "мышь колесо срезы следующий wheel up scroll",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Предыдущий срез колесом мыши",
        keys: "Колесо вниз",
        keywords: "мышь колесо срезы предыдущий wheel down scroll",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Листать срезы перетаскиванием ЛКМ вверх — следующий, вниз — предыдущий",
        keys: "Тянуть ЛКМ",
        keywords: "мышь лкм левая кнопка перетаскивание листание срезы drag scroll left button primary тянуть вверх вниз",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Перейти на первый срез",
        keys: "Shift+G",
        keywords: "серия серии срезы начало начало серии начало срезов первый первый срез первый срез серии g shift+g переход jump first beginning start",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Перейти на последний срез (два G подряд)",
        keys: "gg",
        keywords: "серия серии срезы конец конец серии конец срезов последний последний срез последний срез серии g gg переход jump last end",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Следующая серия с первого среза (Ю)",
        keys: "Shift+.",
        keywords: "серия серии следующая next series shift+. shift period точка ю реконструкция",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Предыдущая серия с первого среза (Б)",
        keys: "Shift+,",
        keywords: "серия серии предыдущая previous series shift+, shift comma запятая б реконструкция",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Серии и срезы",
        action: "Обе реконструкции: открыть общую папку и переключать серии по одной",
        keys: "2, затем Shift+. / Shift+,",
        keywords: "серия серии реконструкция реконструкции обе реконструкции общая папка следующая предыдущая с первого среза физические клавиши ю б shift+. shift+, series reconstruction одна серия",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Список серий",
        action: "Открыть временный список серий",
        keys: "S / клик по строке снимка, подписи или пустому месту",
        keywords: "серия серии список список серий временный каталог выбрать переключить s строка снимка подпись пустое место окно место цель мышь",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Список серий",
        action: "Список серий: переместить фокус без смены кадров",
        keys: "J / Вниз, K / Вверх",
        keywords: "серия серии список список серий временный фокус выбор j k стрелки вниз вверх прокрутка",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Список серий",
        action: "Список серий: открыть серию с фокусом в целевом месте",
        keys: "Enter / клик",
        keywords: "серия серии список список серий временный открыть выбрать enter клик мышь цель место окно назначить повтор",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Список серий",
        action: "Список серий: закрыть без изменений",
        keys: "Esc / клик по фону",
        keywords: "серия серии список список серий временный отмена закрыть esc фон",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Удерживая Z, приблизить изображение (якорь — центр)",
        keys: "Z + J / Вниз",
        keywords: "зум zoom масштаб приблизить увеличить zoom in z j down",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Удерживая Z, отдалить изображение (якорь — центр)",
        keys: "Z + K / Вверх",
        keywords: "зум zoom масштаб отдалить уменьшить zoom out z k up",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Удерживая Z, ведите мышь без кнопок: вверх — приблизить, вниз — отдалить",
        keys: "Z+мышь",
        keywords: "масштаб зум zoom мышью без лкм",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Приблизить без Z (удержание повторяется)",
        keys: "+ / =",
        keywords: "зум zoom масштаб приблизить zoom in плюс равно plus equals",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Отдалить без Z (удержание повторяется)",
        keys: "-",
        keywords: "зум zoom масштаб отдалить zoom out минус minus",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Сдвинуть изображение влево",
        keys: "Q+H или Ctrl+H",
        keywords: "панорамирование сдвиг pan move left ctrl h",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Сдвинуть изображение вниз",
        keys: "Q+J или Ctrl+J",
        keywords: "панорамирование сдвиг pan move down ctrl j",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Сдвинуть изображение вверх",
        keys: "Q+K или Ctrl+K",
        keywords: "панорамирование сдвиг pan move up ctrl k",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Сдвинуть изображение вправо",
        keys: "Q+L или Ctrl+L",
        keywords: "панорамирование сдвиг pan move right ctrl l",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Зум относительно курсора: вверх ближе, вниз дальше",
        keys: "Тянуть ПКМ",
        keywords: "мышь пкм правая кнопка zoom зум drag перетаскивание right mouse drag",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Средняя кнопка: тянет изображение за курсором",
        keys: "СКМ-перетаскивание",
        keywords: "мышь средняя кнопка pan панорамирование перемещение middle drag",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Вернуть вписывание и центр",
        keys: "Двойной клик СКМ",
        keywords: "вписывание сброс камеры fit reset центр middle double click двойной",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Масштаб и перемещение",
        action: "Вписать текущий срез и отцентрировать в 2D или MPR, даже если в фокусе строка серии",
        keys: "Space",
        keywords: "вписать вписывание текущий срез fit центр сброс камеры space пробел",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Окна W/C",
        action: "Окно 1 (название и W/C настраиваются по F2)",
        keys: "1",
        keywords: "окно w/c wc пресет window windows 1",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Окна W/C",
        action: "Окно 2 (название и W/C настраиваются по F2)",
        keys: "2",
        keywords: "окно w/c wc пресет window windows 2",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Окна W/C",
        action: "Окно 3 (название и W/C настраиваются по F2)",
        keys: "3",
        keywords: "окно w/c wc пресет window windows 3",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Окна W/C",
        action: "Окно 4 (название и W/C настраиваются по F2)",
        keys: "4",
        keywords: "окно w/c wc пресет window windows 4",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Окна W/C",
        action: "Выбрать дополнительное окно W/C (добавить и назначить клавишу в F2)",
        keys: "5, 6, 7, 8, 9, 0",
        keywords: "окно пресет горячая клавиша хоткей ширина центр",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Окна W/C",
        action: "Ручная коррекция W/C: зажать W и двигать мышь без кнопки",
        keys: "W + мышь",
        keywords: "мышь движение яркость контраст ширина центр window level w/c w ц зажать коррекция ручная без кнопки",
    },
    HelpEntry {
        topic: HelpTopic::Viewing,
        section: "Снимок",
        action: "Показать или скрыть строку снимка (W/C и размер)",
        keys: "I",
        keywords: "информация строка снимка info показать скрыть i",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Раскладка и фокус",
        action: "Выбрать раскладку окон: 1 — одно, 2 — два рядом, 4 — сетка",
        keys: "V, затем 1 / 2 / 4 или клик",
        keywords: "раскладка окна окно сетка одно два рядом выбор временный v 1 2 4 клик фон отмена",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Раскладка и фокус",
        action: "Переключить фокус между видимыми окнами (H — назад, L — вперёд)",
        keys: "H / L",
        keywords: "фокус окно окна место сетка места видимые пустые h l циклически переключить раскрытие возврат",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Раскладка и фокус",
        action: "Раскрыть активное окно или вернуть сетку",
        keys: "Enter / двойной клик ЛКМ по изображению",
        keywords: "раскрыть раскрытие вернуть вернуться сетка enter двойной клик лкм мышь фокус последнее",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Настройка ориентиров",
        action: "Настройка ориентиров: принять показанный кадр и точку прицела",
        keys: "Enter / кнопка Принять",
        keywords: "связь синхронизация ориентир прицел кадр принять enter кнопка точка",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Настройка ориентиров",
        action: "Настройка ориентиров: отменить и вернуть прежнее состояние",
        keys: "Esc / кнопка Отмена",
        keywords: "связь синхронизация ориентир отмена отменить esc кнопка вернуть прежнее состояние",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Настройка ориентиров",
        action: "Настройка ориентиров: листать срезы текущего окна",
        keys: "J/K, колесо или ЛКМ; gg — последний срез, Shift+G — первый",
        keywords: "связь ориентир листать срезы текущее окно j k колесо лкм",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Настройка ориентиров",
        action: "Настройка ориентиров: точно двигать снимок под прицел (шаг клавиатуры уменьшен вчетверо)",
        keys: "Q+H/J/K/L, средняя кнопка",
        keywords: "связь ориентир сдвиг снимок прицел q+h q+j q+k q+l ctrl+h ctrl+j ctrl+k ctrl+l средняя кнопка мышь",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Настройка ориентиров",
        action: "Настройка ориентиров: масштабировать от центра",
        keys: "Z+J/K, + / -, правая кнопка",
        keywords: "связь ориентир масштаб центр z+j z+k z j k плюс минус правая кнопка мышь",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Связь окон: открыть временное меню связи",
        keys: "C / клик по значку цепочки",
        keywords: "связь синхронизация меню окна c клик подпись состояние разъединить ориентиры поправка",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Меню связи: перейти к соседнему пункту",
        keys: "J / K",
        keywords: "связь меню связи j k стрелки пункт выбор фокус",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Меню связи: выполнить выбранный пункт",
        keys: "Enter / клик",
        keywords: "связь меню связи enter клик выполнить выбрать",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Меню связи: задать или заменить ориентиры",
        keys: "Пункт «Задать ориентиры» / «Заменить ориентиры»",
        keywords: "связь меню связи ориентиры задать заменить ориентиры переназначить",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Меню связи: подтвердить приблизительную связь (≈) при наклоне до 5°",
        keys: "Enter / пункт «Связать приблизительно»",
        keywords: "связь меню связи приблизительная приблизительную ≈ наклоне наклон угол максимальный 5 enter",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Меню связи: разъединить окна",
        keys: "Пункт «Разъединить»",
        keywords: "связь меню связи разъединить разорвать",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Меню связи: поправка активного места",
        keys: "Пункт «Поправка активного места»",
        keywords: "связь меню связи поправка активное место",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Меню связи: закрыть без изменений",
        keys: "Esc / пункт «Отмена»",
        keywords: "связь меню связи отмена отменить закрыть esc",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Связь: общие J/K, колесо, ЛКМ, масштаб, сдвиг и W/C",
        keys: "J/K, колесо, ЛКМ, Z, Space, W",
        keywords: "связь синхронизация общие срезы колесо лкм масштаб сдвиг w/c",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Связь: при быстрой прокрутке возможен пропуск промежуточных кадров",
        keys: "J/K, колесо, ЛКМ",
        keywords: "связь синхронизация прокрутка быстрая пропуск промежуточных кадров",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Связь: вне покрытия — серый фон, ведёт покрывающая серия",
        keys: "J/K, колесо, ЛКМ",
        keywords: "связь синхронизация вне диапазона вне покрытия покрытие серый фон ведёт покрывающая серия",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Связь: если покрытие пусто, прокрутите назад до ближайшего края",
        keys: "J/K, колесо, ЛКМ",
        keywords: "связь синхронизация пусты все покрытие прокрутите назад ближайшего края",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Связь: править глубину только активного места (удерживайте Alt)",
        keys: "Alt+J/K, Alt+колесо, Alt+ЛКМ",
        keywords: "связь поправка глубина активное место alt удержание колесо лкм",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Связь: править сдвиг только активного места (удерживайте Alt)",
        keys: "Alt+Q+H/J/K/L (или Alt+Ctrl+H/J/K/L), Alt+средняя кнопка",
        keywords: "связь поправка сдвиг активное место alt ctrl h j k l средняя кнопка",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Связь: поправка активного места из меню (мышь и клавиатура)",
        keys: "меню связи: Поправка; J/K, колесо, ЛКМ, Q+H/J/K/L, средняя кнопка; Esc — готово",
        keywords: "связь поправка меню мышь клавиатура готово esc глубина сдвиг",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Связь: смена раскладки, серии участника или заполнение пустого места разрывают связь, парный MPR сохраняет связь",
        keys: "V, S, Tab, M",
        keywords: "связь разрыв разорвут разорвёт раскладка серия участник пустое место mpr v s tab m парный сохраняет",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Клик переводит фокус в окно под курсором, наведение не меняет фокус",
        keys: "Мышь",
        keywords: "мышь клик фокус окно место рамка наведение переход соседнее",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Колесо или начало жеста адресуют окно под указателем",
        keys: "Колесо / жест мыши",
        keywords: "колесо мышь жест окно место указатель наведение обращение адрес",
    },
    HelpEntry {
        topic: HelpTopic::WindowsLink,
        section: "Связь окон",
        action: "Жест мыши: захват не переходит к соседнему окну",
        keys: "Жест мыши",
        keywords: "захват не переходит соседнее граница наведение колесо жест окно место",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "Проекция MPR: исходная, сагиттальная, корональная (Tab)",
        keys: "Tab",
        keywords: "mpr кт объём проекция аксиальная сагиттальная корональная срез tab переключить вид",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "MPR: три равные панели (исходная, сагиттальная, корональная), повтор — одна панель. Enter раскрывает активную панель или возвращает три",
        keys: "M / Enter",
        keywords: "mpr кт объём панели колонки раскладка три панели одна панель m enter раскрыть развернуть вид",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "Выбрать соседнюю панель MPR (H — левее, L — правее)",
        keys: "H / L",
        keywords: "mpr панели выбор соседняя панель h l фокус активная панель вне удержания r",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "MPR: перекрестье — показать или скрыть линии пересечений плоскостей",
        keys: "C",
        keywords: "mpr перекрестье линии пересечение видимость c скрыть показать крест",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "MPR: перекрестье — перетаскивание ЛКМ за центр сдвигает общую точку, как Shift+H/J/K/L",
        keys: "ЛКМ за центр перекрестья",
        keywords: "mpr перекрестье центр перетаскивание лкм мышь протяжка сдвиг общая точка как shift+h shift+j shift+k shift+l",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "MPR: перекрестье — перетаскивание ЛКМ за линию поворачивает плоскости вокруг нормали активной панели, как R+H/L",
        keys: "ЛКМ за линию перекрестья",
        keywords: "mpr перекрестье линия ребро край перетаскивание лкм мышь протяжка поворот вращение наклон r+h r+l",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "MPR: сдвинуть общую точку в плоскости активной панели (Shift+H/J/K/L)",
        keys: "Shift+H / Shift+J / Shift+K / Shift+L",
        keywords: "mpr точка сдвиг воксель плоскость активная панель shift+h shift+j shift+k shift+l удержание a",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "MPR: повернуть плоскости вокруг нормали активной панели (H — против часовой, L — по часовой), шаг 1°",
        keys: "R + H / R + L",
        keywords: "mpr поворот вращение наклон косая плоскость r h l повернуть плоскости против по часовой стрелке a ускоряет удержание",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "MPR: сбросить поворот к базису серии и вернуть обычный срез (однократно)",
        keys: "Shift+R",
        keywords: "mpr сброс поворота ориентация базис серии shift+r reset наклон обычный срез толщина слой mip среднее",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "Из MPR в сетку: вернуться к исходному 2D активного окна",
        keys: "V",
        keywords: "mpr сетка окно активное 2d возврат вернуть исходную исходная раскладка раскрытие место v владелец",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "MPR 1×1: выбор раскладки V возвращает в 2D",
        keys: "V, затем 1 / 2 / 4",
        keywords: "mpr 1×1 одно панель возврат 2d раскладка v 1 2 4 выбор",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Плоскости MPR",
        action: "MPR 1×1: Esc оставляет MPR при отмене выбора раскладки",
        keys: "Esc / клик по фону",
        keywords: "mpr 1×1 отмена esc фон клик оставляет остаться v раскладка",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой MPR",
        action: "Толстый слой MPR: открыть выбор режима (обычный срез, среднее, MIP) и толщины 0.5–100 мм",
        keys: "Клик по толщине",
        keywords: "mpr толстый слой проекция режим обычный среднее mip толщина мм слой кнопка выбор",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой MPR",
        action: "Удерживайте X и двигайте мышь вверх/вниз без кнопок или меняйте толщину клавишами K/J (±0,5 мм). Увеличение с обычного среза включает MIP, ниже 0,5 мм — возврат к обычному срезу",
        keys: "X+K / X+J / X+мышь",
        keywords: "толщина слой 2d mpr пара mip среднее протяжка удержание",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой MPR",
        action: "Толстый слой MPR: вернуть обычный срез одним действием",
        keys: "Shift+R",
        keywords: "mpr толстый слой обычный срез вернуть возврат одним действием shift+r",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой MPR",
        action: "Толстый слой MPR: выбрать предыдущую или следующую быструю толщину 3, 5, 10, 20, 30, 50, 100 мм",
        keys: ", / .",
        keywords: "mpr толстый слой толщина быстрые пресеты 3 5 10 20 30 50 100 мм запятая точка шаг",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой MPR",
        action: "Толстый слой MPR: в меню 1 — обычный срез, 2 — среднее, 3 — MIP, точная толщина полем или шагом 0.5 мм",
        keys: "1 / 2 / 3, − / +, Enter",
        keywords: "mpr толстый слой меню режим 1 2 3 обычный среднее mip толщина точная настройка шаг 0.5 мм плюс минус enter",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой MPR",
        action: "Толстый слой MPR: подпись сверху относится к показанному результату — среднее или максимум по лучу",
        keys: "—",
        keywords: "mpr толстый слой подпись панели результат среднее максимум по лучу mip толщина готовый",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой MPR",
        action: "Толстый слой MPR: измерения скрыты и новые недоступны, вернитесь к обычному срезу (Shift+R), сохранённые измерения восстановятся",
        keys: "Shift+R",
        keywords: "mpr толстый слой измерения скрыты недоступны запрещены обычный срез shift+r восстановятся сохранённые память",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой MPR",
        action: "Толстый слой MPR: J/K, колесо и протяжка ЛКМ листают срезы тем же шагом, толщина его не меняет. При быстрой протяжке ЛКМ возможен пропуск промежуточных кадров",
        keys: "J / K, колесо, ЛКМ",
        keywords: "mpr толстый слой прокрутка листание срезы шаг j k колесо протяжка лкм толщина не меняет",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой MPR",
        action: "Толстый слой MPR: клик по толщине в верхней строке открывает меню. В 2D и MPR можно нажать ПКМ по строке серии",
        keys: "ЛКМ по толщине / ПКМ по серии",
        keywords: "mpr толстый слой мышь верхняя строка толщина режим",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой из 2D",
        action: "Толстый слой из 2D: ПКМ по строке серии открывает выбор среднего или MIP и толщины и готовит объём на исходном срезе без меню MPR",
        keys: "ПКМ по строке серии, 2 / 3, Enter",
        keywords: "2d толстый слой из 2d среднее mip толщина пкм слой исходный срез объём загрузка enter 2 3",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой из 2D",
        action: "Толстый слой из 2D: сохранить серию, физический центр, ориентацию исходного среза (включая косую), W/C и масштаб",
        keys: "—",
        keywords: "толстый слой из 2d серия физический центр ориентация исходного среза косая wc окно масштаб сохранить",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой из 2D",
        action: "Толстый слой из 2D: неподдерживаемая геометрия или нехватка памяти — отказ остаётся в 2D, Esc отменяет загрузку",
        keys: "Esc",
        keywords: "толстый слой из 2d отказ ошибка геометрия память бюджет отмена загрузка esc 2d",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Толстый слой из 2D",
        action: "Толстый слой из 2D: возврат к соответствующему реальному кадру исходной серии (после прокрутки — к нему, без движения — к исходному)",
        keys: "V, затем 1 / 2 / 4",
        keywords: "толстый слой из 2d возврат вернуть реальный кадр исходный соответствующий прокрутка v 2d",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR из связанной 1×2: Tab открывает две корональные панели",
        keys: "Tab",
        keywords: "парный парный mpr две даты корональные панели tab связь 1×2",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR из связанной 1×2: M открывает поправку активной даты с возвратом в пару",
        keys: "M",
        keywords: "парный парный mpr поправка активная дата возврат пара связь 1×2 m",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR: H/L или клик выбирают дату",
        keys: "H / L, клик",
        keywords: "парный mpr фокус дата панель h l клик мышь тройка выбирают дату",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR: раскрыть активную дату на весь экран или вернуть обе панели",
        keys: "Enter / двойной клик ЛКМ по панели",
        keywords: "парный mpr развернуть раскрытие сравнение окно дата две даты пара возврат полный экран",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR: C включает или скрывает перекрестье",
        keys: "C",
        keywords: "парный mpr перекрестье c скрыть показать",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR: H/L или клик выбирают панель в поправке",
        keys: "H / L, клик",
        keywords: "парный mpr поправка панель h l клик мышь выбирают панель тройка",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Поправка в парном MPR: сдвинуть общую точку активной даты",
        keys: "Shift+H/J/K/L",
        keywords: "парный mpr поправка точка сдвиг shift+h shift+j shift+k shift+l активная дата",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Поправка в парном MPR: повернуть ориентацию активной даты",
        keys: "R+H/L, кнопки −1°, +1°",
        keywords: "парный mpr поправка поворот вращение наклон ориентация активная дата мышь кнопки −1° +1° r+h r+l shift",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Поправка в парном MPR: сбросить ориентацию активной даты и вернуть обычный срез",
        keys: "Shift+R, кнопка Сброс",
        keywords: "парный mpr поправка сброс поворота ориентация активная дата shift+r кнопка сброс обычный срез",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Из парного MPR в 2D: принять точки обеих дат и вернуть раскладку 1×2, связь, масштаб и W/C",
        keys: "V / кнопка 2D",
        keywords: "парный mpr 2d возврат вернуть точки обеих дат связь опоры масштаб wc раскладка 1×2 кнопка v",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR: в связанной 2×2 не открывается — нужны раскладка 1×2 и привязка",
        keys: "Tab / M",
        keywords: "парный mpr 2×2 сетка ограничение связь раскладка 1×2 привязка tab m",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR: Tab и M без связи работают с активной серией",
        keys: "Tab / M",
        keywords: "парный mpr независимый режим активная серия связь tab m ограничение",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Мышь в парном MPR: клик выбирает дату или панель",
        keys: "ЛКМ",
        keywords: "парный mpr мышь клик дата панель лкм",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Мышь в парном MPR: колесо или проводка ЛКМ — прокрутка до края последней видимой даты",
        keys: "Колесо / проводка ЛКМ",
        keywords: "парный mpr мышь колесо проводка лкм прокрутка последней видимой даты",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Мышь в парном MPR: СКМ — общий сдвиг",
        keys: "СКМ",
        keywords: "парный mpr мышь скм общий сдвиг",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Мышь в парном MPR: ПКМ — масштаб",
        keys: "ПКМ",
        keywords: "парный mpr мышь пкм масштаб",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Мышь в парном MPR: Alt+ЛКМ или Alt+СКМ — поправка",
        keys: "Alt+ЛКМ / Alt+СКМ",
        keywords: "парный mpr мышь alt alt+лкм alt+скм поправка",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Мышь в парном MPR: кнопки выбирают проекцию, поправку, поворот, слой и 2D",
        keys: "Кнопки мыши",
        keywords: "парный mpr мышь кнопка проекция поправка поворот слой 2d",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR: согласованный толстый слой — один режим и одна толщина в мм для двух дат, подписи и панели только после общей подготовки",
        keys: "ПКМ по «Проекция», Shift+R, , / .",
        keywords: "парный mpr толстый слой согласованный слой две даты даты один режим одна толщина мм среднее mip обычный срез пкм проекция верхняя строка shift+r запятая точка пресеты",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR: в меню слоя 1 — обычный срез, 2 — среднее, 3 — MIP, точная толщина полем или кнопками −/+ 0.5 мм",
        keys: "1 / 2 / 3, − / +, Enter",
        keywords: "парный mpr толстый слой меню режим 1 2 3 обычный среднее mip толщина точная поле плюс минус enter слой 0.5 мм",
    },
    HelpEntry {
        topic: HelpTopic::Mpr,
        section: "Парный MPR",
        action: "Парный MPR: на слое измерения скрыты и новые недоступны, а центр вне покрытия остаётся без изображения даже при заходящем крае слоя",
        keys: "Shift+R",
        keywords: "парный mpr толстый слой измерения скрыты недоступны вне покрытия центр без изображения край слоя обычный срез shift+r бюджет отказ расчёт текстура сохранить пару",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Начать отрезок с первой точки",
        keys: "Shift+D",
        keywords: "измерение измерения линейка отрезок длина мм ruler line measure shift+d начать отменить первая точка лкм тянуть повтор",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Включить или убрать угол Кобба: две прямые по протяжкам ЛКМ (только меньший угол 0–90°, без переключения на тупой)",
        keys: "B",
        keywords: "измерение угол кобб кобба две прямые линии пластинки меньший 0–90 без переключения на тупой b протяжка лкм",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Включить или убрать перекрёстную линейку (две шкалы в мм)",
        keys: "D",
        keywords: "измерение измерения перекрёстная линейка шкала шкалы мм градусы d включить отменить",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Двигать центр перекрёстной линейки клавишами или мышью по изображению",
        keys: "H / J / K / L или тянуть ЛКМ",
        keywords: "измерение перекрёстная линейка центр двигать влево вниз вверх вправо h j k l move",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Повернуть перекрёстную линейку на 1° вокруг центра",
        keys: "R+H / R+L",
        keywords: "измерение перекрёстная линейка поворот повернуть угол градус rotate",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Листать срезы, сохраняя временную перекрёстную линейку в серии",
        keys: "Вверх / Вниз",
        keywords: "измерение перекрёстная линейка листание срезы серия временная стрелки scroll slice",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Рамка перекрёстной линейки: ширина H/L, высота J/K, шаг 0,1 мм, удержание ускоряет. Enter закрепляет рамку или отрезок",
        keys: "Shift+H / Shift+J / Shift+K / Shift+L",
        keywords: "измерение перекрёстная линейка рамка границы размеры мм enter shift+h shift+j shift+k shift+l",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Сбросить рамку перекрёстной линейки, сохранив центр и угол",
        keys: "Backspace",
        keywords: "измерение перекрёстная линейка рамка сброс границы backspace",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Двигать выбранный конец отрезка или прямой Кобба",
        keys: "H / J / K / L",
        keywords: "измерение линейка отрезок кобб конец двигать влево вниз вверх вправо h j k l move end",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Двигать центр или менять размеры эллипса",
        keys: "H / J / K / L",
        keywords: "измерение эллипс центр размеры полуоси двигать h j k l move",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Начать или отменить эллипс со средней плотностью на показанной плоскости (на косой — по интерполированным HU)",
        keys: "E",
        keywords: "измерение эллипс плотность среднее hu e начать отменить плоскость косая интерполированные hu маска",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Пропорционально увеличить или уменьшить полуоси эллипса",
        keys: "+ / = / -",
        keywords: "измерение эллипс полуоси пропорционально размер плюс минус равно e",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Уменьшить или увеличить ширину эллипса",
        keys: "Shift+H / Shift+L",
        keywords: "измерение эллипс ширина полуось уменьшить увеличить shift+h shift+l",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Увеличить или уменьшить высоту эллипса",
        keys: "Shift+J / Shift+K",
        keywords: "измерение эллипс высота полуось увеличить уменьшить shift+j shift+k",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Двигать эллипс изнутри",
        keys: "ЛКМ изнутри",
        keywords: "мышь лкм эллипс центр тянуть drag move изнутри",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Менять полуось эллипса за маркер на оси",
        keys: "ЛКМ за маркер",
        keywords: "мышь лкм эллипс маркер ось полуось тянуть drag resize",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Переключить активный конец отрезка или прямой Кобба (Space)",
        keys: "Space",
        keywords: "измерение линейка отрезок кобб конец линия переключить space пробел shift+d",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Зафиксировать временное измерение на показанном кадре или плоскости MPR, даже если в фокусе строка серии",
        keys: "Enter",
        keywords: "измерение линейка отрезок эллипс кобб зафиксировать оставить enter фиксация плоскость mpr косая фокус строка серии",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Отменить временное измерение или выйти из инструмента",
        keys: "Esc / повтор инструмента",
        keywords: "измерение линейка отрезок эллипс кобб перекрёстная шкала отмена отменить выход esc escape повтор",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Удалить все сохранённые измерения во всех сериях и на всех плоскостях без подтверждения",
        keys: "Delete",
        keywords: "измерение измерения удалить все очистить delete подтверждение серия плоскость mpr косая",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Навигация по измерениям",
        action: "Перейти к следующему сохранённому измерению: его серии и срезу в 2D или плоскости MPR",
        keys: "N",
        keywords: "измерение измерения навигация следующее следующая находка вперёд n серия срез im mpr плоскость косая",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Навигация по измерениям",
        action: "Перейти к предыдущему сохранённому измерению: его серии и срезу в 2D или плоскости MPR",
        keys: "P",
        keywords: "измерение измерения навигация предыдущее предыдущая находка назад p серия срез im mpr плоскость косая",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Навигация по измерениям",
        action: "Показать или скрыть поверх изображения на всю высоту боковую панель со списком сохранённых измерений (серия и Im или плоскость MPR), при открытии выделен первый элемент",
        keys: "F3 / Esc",
        keywords: "измерение измерения панель список боковая поверх изображения на всю высоту f3 esc закрыть показать скрыть все сохранённые серия im mpr плоскость первый элемент выделен",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Навигация по измерениям",
        action: "В панели измерений выделить следующее сохранённое измерение",
        keys: "J",
        keywords: "измерение измерения панель список навигация выделение следующее вперёд j находка",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Навигация по измерениям",
        action: "В панели измерений выделить предыдущее сохранённое измерение",
        keys: "K",
        keywords: "измерение измерения панель список навигация выделение предыдущее назад k находка",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Навигация по измерениям",
        action: "Открыть выделенное в панели измерений измерение: перейти к его серии и срезу или к плоскости MPR и показать на экране",
        keys: "Enter / двойной клик ЛКМ",
        keywords: "измерение измерения панель список открыть показать перейти серия срез mpr плоскость enter двойной клик лкм находка",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Двигать конец отрезка или прямой Кобба мышью",
        keys: "ЛКМ по маркеру",
        keywords: "мышь лкм маркер конец отрезок кобб измерение тянуть drag mouse",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Задать новую линию протяжкой ЛКМ по изображению",
        keys: "Протяжка ЛКМ",
        keywords: "мышь лкм протяжка линия отрезок кобб эллипс измерение тянуть drag mouse",
    },
    HelpEntry {
        topic: HelpTopic::Measurement,
        section: "Инструменты измерений",
        action: "Удерживая Z, приблизить или отдалить относительно якоря инструмента",
        keys: "Z + J / K",
        keywords: "измерение зум zoom масштаб якорь инструмент z j k",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Настройки",
        action: "Инверсия клавиатурного панорамирования Q+H/J/K/L (или Ctrl)",
        keys: "F12",
        keywords: "инверсия инвертировать панорамирование pan invert ctrl h j k l настройки f12",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Настройки",
        action: "Шаг клавиатурного зума (1-10%, обычно 2%)",
        keys: "F12",
        keywords: "шаг зума настройки f12 zoom step процент масштаб",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Настройки",
        action: "Настроить окна W/C: добавить или удалить пресет, задать название, ширину и центр — F2",
        keys: "F2",
        keywords: "настроить окна w/c wc названия ширина центр пресеты f2 windows edit",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Настройки измерений",
        action: "Выбрать показатели подписи эллипса: среднее, минимум, максимум, SD, площадь",
        keys: "F12",
        keywords: "измерение эллипс плотность показатели подпись среднее минимум максимум sd стандартное отклонение площадь f12",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Настройки измерений",
        action: "Цвета измерений: отрезок, линейка, эллипс",
        keys: "F12",
        keywords: "измерение измерения цвет цвета rgb hex оттенок отрезок линейка эллипс настройки f12",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Настройки измерений",
        action: "Скорости эллипса: смещение центра, изменение полуоси и пропорциональный шаг",
        keys: "F12",
        keywords: "измерение эллипс скорость шаг смещение центра полуось радиус диаметр пропорционально проценты настройки f12",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Настройки",
        action: "Скрывать курсор после 1 с бездействия над областью просмотра",
        keys: "F12: Интерфейс",
        keywords: "курсор указатель скрывать скрыть бездействие таймер интерфейс f12 cursor hide idle",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Настройки",
        action: "Открыть настройки управления (прокрутка, зум, инверсия, показатели эллипса, цвета измерений, скрытие курсора)",
        keys: "F12",
        keywords: "настройки управление f12 прокрутка шаг зума инверсия показатели плотности эллипса скрытие курсора settings",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Справка и общее",
        action: "Открыть эту справку по управлению",
        keys: "F1",
        keywords: "справка помощь help f1 поиск управление",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Справка и общее",
        action: "Закрыть справку",
        keys: "F1",
        keywords: "справка f1 help доступность ошибка импорт закрыть",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Справка и общее",
        action: "Отменить действие или закрыть диалог, не выходя из приложения",
        keys: "Esc",
        keywords: "закрыть отмена escape esc help settings",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Справка и общее",
        action: "Переключить полноэкранный режим приложения и обычное окно",
        keys: "F11",
        keywords: "на весь экран полный экран выйти fullscreen оконный режим",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Справка и общее",
        action: "Закрыть приложение средствами системы",
        keys: "Крестик окна или системное сочетание (обычно Alt+F4)",
        keywords: "закрыть выход приложение exit alt f4",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Справка и общее",
        action: "Ускорение удержаний клавишей A (Ф): интервал вдвое короче, минимум 4 мс",
        keys: "A",
        keywords: "клавиша a ф ускоритель ускорение повтор интервал быстрее hold acceleration accelerator",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Общие клавиши",
        action: "Панорамирование клавиатурой, Ctrl имеет приоритет над Z",
        keys: "Ctrl",
        keywords: "модификатор ctrl панорамирование pan priority приоритет",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Общие клавиши",
        action: "Общее: Alt или Meta блокируют клавиатурные жесты",
        keys: "Alt / Meta",
        keywords: "модификатор alt meta command блокировка block",
    },
    HelpEntry {
        topic: HelpTopic::Settings,
        section: "Общие клавиши",
        action: "Последняя зажатая клавиша активна, отпустите её для возврата к предыдущей",
        keys: "J / K / Z / Ctrl",
        keywords: "удержание перекрытие возобновление repeat overlap hold last press зажатая",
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
                "{} {} {} {} {}",
                entry.topic.title(),
                entry.section,
                entry.action,
                entry.keys,
                entry.keywords
            ));
            tokens.iter().all(|token| haystack.contains(token))
        })
        .collect()
}

/// Entries of one topic in declared order, without duplicating the table.
pub fn entries_in_topic(topic: HelpTopic) -> Vec<&'static HelpEntry> {
    HELP_ENTRIES
        .iter()
        .filter(|entry| entry.topic == topic)
        .collect()
}

/// Search all topics; an empty query keeps the entries of `topic`.
pub fn filter_for_topic(query: &str, topic: HelpTopic) -> Vec<&'static HelpEntry> {
    if query.trim().is_empty() {
        entries_in_topic(topic)
    } else {
        filter(query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn actions(query: &str) -> Vec<&'static str> {
        filter(query)
            .into_iter()
            .map(|entry| entry.action)
            .collect()
    }

    fn topic_actions(topic: HelpTopic) -> Vec<&'static str> {
        entries_in_topic(topic)
            .into_iter()
            .map(|entry| entry.action)
            .collect()
    }

    fn haystack(entry: &HelpEntry) -> String {
        format!(
            "{} {} {} {} {}",
            entry.topic.title(),
            entry.section,
            entry.action,
            entry.keys,
            entry.keywords
        )
        .to_lowercase()
    }

    #[test]
    fn list_is_non_empty_and_grouped_by_topics() {
        assert!(!HELP_ENTRIES.is_empty());
        for entry in HELP_ENTRIES {
            assert!(!entry.section.is_empty());
            assert!(!entry.action.is_empty());
            assert!(!entry.keys.is_empty());
            assert!(!entry.keywords.is_empty());
            assert!(!entry.action.contains(';'), "{}", entry.action);
            assert!(HelpTopic::ALL.contains(&entry.topic));
        }
        for topic in HelpTopic::ALL {
            assert!(
                HELP_ENTRIES.iter().any(|entry| entry.topic == topic),
                "{topic}"
            );
        }
        let mut seen_actions = HashSet::new();
        for entry in HELP_ENTRIES {
            assert!(
                seen_actions.insert(entry.action),
                "duplicate action {}",
                entry.action
            );
        }
    }

    #[test]
    fn empty_or_whitespace_query_returns_all_entries() {
        assert_eq!(filter(""), HELP_ENTRIES.iter().collect::<Vec<_>>());
        assert_eq!(filter("   \t\n "), HELP_ENTRIES.iter().collect::<Vec<_>>());
        for topic in HelpTopic::ALL {
            assert_eq!(
                filter_for_topic("", topic),
                entries_in_topic(topic),
                "{topic}"
            );
            assert_eq!(
                filter_for_topic(" \t ", topic),
                entries_in_topic(topic),
                "{topic}"
            );
            assert!(entries_in_topic(topic)
                .iter()
                .all(|entry| entry.topic == topic));
        }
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
            "Кобб",
            "папка",
            "архив",
            "вне покрытия",
            "Ctrl+Enter",
            "Alt+ЛКМ",
            "R+H",
            "Shift+G",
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
        for query in ["дополнительное окно", "хоткей", "5", "0"] {
            assert!(actions(query)
                .iter()
                .any(|action| action.contains("дополнительное окно")));
        }
        assert!(actions("настроить окна")
            .iter()
            .any(|action| action.contains("Настроить окна")));
        assert!(actions("F5")
            .iter()
            .any(|action| action.contains("Вернуться к выбору и обновить список")));
        assert!(filter("обновить список")
            .iter()
            .any(|entry| entry.keys == "F5"));
        assert!(actions("Ctrl+D").contains(&"Сделать текущую папку рабочей"));
        assert!(actions("Ctrl+Shift+D").contains(&"Сбросить рабочую папку"));
        assert!(actions("Ctrl+Backspace")
            .iter()
            .any(|action| action.contains("После ошибки чтения")));
        for query in ["список серий", "временный список", "S", "Серии"]
        {
            assert!(!filter(query).is_empty(), "{query:?}");
        }
        assert!(actions("строка снимка").contains(&"Открыть временный список серий"));
        assert!(actions("подпись").contains(&"Открыть временный список серий"));
        assert!(actions("пустое место").contains(&"Открыть временный список серий"));
        assert!(actions("клик по фону").contains(&"Список серий: закрыть без изменений"));
        assert!(actions("чекбокс").iter().any(|a| a.contains("квадрату")));
        assert!(actions("фильтр")
            .iter()
            .any(|action| action.contains("Папки и архивы ZIP")));
        assert!(actions("сортировка")
            .iter()
            .any(|action| action.contains("недавно изменённые")));
        assert!(actions("рабочая")
            .iter()
            .any(|action| action.contains("рабочей")));
        assert!(actions("сбросить рабочую")
            .iter()
            .any(|action| action.contains("Сбросить рабочую папку")));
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
            ("F11", "полноэкранный режим"),
            ("на весь экран", "обычное окно"),
            ("gg", "Настройка ориентиров"),
            ("Shift+G", "Настройка ориентиров"),
            ("прицел", "вчетверо"),
            ("Q+H", "влево"),
            ("Q+J", "Настройка ориентиров"),
            ("цепочки", "меню связи"),
            ("прокрутке", "промежуточных кадров"),
            ("серый фон", "вне покрытия"),
            ("наклоне", "приблизительную"),
            ("угол", "приблизительную"),
        ] {
            assert!(actions(query)
                .iter()
                .any(|action| action.contains(expected)));
        }
        assert!(actions("ближайшего края")
            .iter()
            .any(|action| action.contains("прокрутите назад")));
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
            .any(|action| action.contains("Удалить все сохранённые измерения")));
        for query in ["N", "следующее измерение", "находка"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("следующему сохранённому измерению")),
                "{query:?}"
            );
        }
        for query in ["P", "предыдущее измерение", "назад"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("предыдущему сохранённому измерению")),
                "{query:?}"
            );
        }
        for query in ["F3", "панель", "список измерений", "Im", "поверх"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("панель со списком сохранённых измерений")),
                "{query:?}"
            );
        }
        for query in ["J", "выделить следующее", "панель измерений"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("выделить следующее сохранённое измерение")),
                "{query:?}"
            );
        }
        for query in ["K", "выделить предыдущее", "панель измерений"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("выделить предыдущее сохранённое измерение")),
                "{query:?}"
            );
        }
        for query in ["Enter", "двойной клик", "открыть выделенное"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("перейти к его серии и срезу")),
                "{query:?}"
            );
        }
        for query in ["показанной плоскости", "интерполированным HU", "косая"]
        {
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
        for query in [
            "ЛКМ за центр",
            "центр перекрестья",
            "перетаскивание перекрестья",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("за центр")),
                "{query:?}"
            );
        }
        for query in ["ЛКМ за линию", "ребро перекрестья", "линия перекрестья"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("за линию")),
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
        for query in ["возврат из MPR", "2D", "исходную сетку", "владелец"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Из MPR в сетку")),
                "{query:?}"
            );
        }
        assert!(actions("верхняя строка")
            .iter()
            .any(|a| a.contains("клик по толщине")));
        for query in ["X+K", "X+J", "X+мышь"] {
            assert!(actions(query).iter().any(|a| a.contains("Удерживайте X")));
        }
        assert!(!actions("X")
            .iter()
            .any(|a| a.contains("открыть выбор режима")));
        assert!(actions("MPR ЛКМ быстрой протяжке")
            .iter()
            .any(|action| action.contains("пропуск промежуточных кадров")));
        for query in ["толстый слой", "MIP", "среднее", "толщина", "Слой"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Толстый слой MPR")),
                "{query:?}"
            );
        }
        for query in ["обычный срез одним", "измерения скрыты", "среднее по лучу"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Толстый слой MPR")),
                "{query:?}"
            );
        }
        for query in [
            "толстый слой из 2D",
            "из 2d",
            "среднее или MIP",
            "исходном срезе",
            "ориентация исходного среза",
            "косая",
            "масштаб и W/C",
            "сохранить серию",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Толстый слой из 2D")),
                "{query:?}"
            );
        }
        for query in [
            "отказ остаётся в 2D",
            "нехватка памяти",
            "отменяет загрузку",
            "реальный кадр",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Толстый слой из 2D")),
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
        for query in [
            "согласованный слой",
            "одна толщина",
            "вне покрытия",
            "ПКМ по «Проекция»",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Парный MPR") && action.contains("сло")),
                "{query:?}"
            );
        }
        for query in [
            "парный MPR Enter",
            "двойной клик дата",
            "сравнение весь экран",
        ] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("раскрыть активную дату")),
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
        for query in ["2×2", "ограничение", "привязка"] {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("в связанной 2×2 не открывается")),
                "{query:?}"
            );
        }
        assert!(actions("независимый режим")
            .iter()
            .any(|action| action.contains("без связи")));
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
        assert!(actions("Z+мышь").iter().any(|a| a.contains("без кнопок")));
        assert!(actions("тянуть ЛКМ")
            .iter()
            .any(|a| a.contains("центр перекрёстной")));
        for query in ["рамка", "Shift+H", "Shift+J", "Shift+K", "Shift+L"] {
            assert!(actions(query)
                .iter()
                .any(|a| a.contains("Рамка перекрёстной")));
        }
        assert!(actions("Backspace")
            .iter()
            .any(|a| a.contains("Сбросить рамку")));
        for query in ["стрелки", "линейка вверх", "линейка вниз"] {
            assert!(actions(query)
                .iter()
                .any(|a| a.contains("временную перекрёстную")));
        }
        for query in ["D", "перекрёстная", "шкала", "поворот", "R+H", "R+L"]
        {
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
        for query in ["вписать", "вписывание", "Space", "пробел", "MPR пробел"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Вписать текущий срез")),
                "{query:?}"
            );
        }
        for query in ["зафиксировать", "Enter", "MPR enter", "фокус строка серии"]
        {
            assert!(
                actions(query)
                    .iter()
                    .any(|action| action.contains("Зафиксировать временное измерение")),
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
    fn opening_topic_carries_the_removed_picker_hint() {
        let opening = entries_in_topic(HelpTopic::Opening);
        let joined = opening
            .iter()
            .map(|entry| haystack(entry))
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            "вниз",
            "вверх",
            "j /",
            "k /",
            "space",
            "ctrl+клик",
            "ctrl+enter",
            "enter",
            "delete",
            "backspace",
            "1",
            "2",
            "квадрату",
            "папка",
            "архив",
            "zip",
            "f5",
        ] {
            assert!(
                joined.contains(needle),
                "opening topic lost picker hint meaning: {needle:?}"
            );
        }
        assert!(opening
            .iter()
            .any(|entry| entry.action.contains("Открыть выбранный объект")));
        assert!(opening
            .iter()
            .any(|entry| entry.action.contains("Войти в выбранную папку")));
        assert!(opening
            .iter()
            .any(|entry| entry.action.contains("Снять все отметки")));
    }

    #[test]
    fn key_contexts_are_separated_by_topic() {
        let viewing = topic_actions(HelpTopic::Viewing);
        let windows = topic_actions(HelpTopic::WindowsLink);
        let mpr = topic_actions(HelpTopic::Mpr);
        let measurement = topic_actions(HelpTopic::Measurement);
        let settings = topic_actions(HelpTopic::Settings);

        assert!(windows
            .iter()
            .any(|action| action.contains("Выбрать раскладку окон")));
        assert!(mpr
            .iter()
            .any(|action| action.contains("выбор раскладки V возвращает в 2D")));
        assert!(mpr
            .iter()
            .any(|action| action.contains("Из парного MPR в 2D")));
        assert!(!viewing
            .iter()
            .any(|action| action.contains("раскладку окон")));

        assert!(mpr
            .iter()
            .any(|action| action.contains("три равные панели")));
        assert!(mpr
            .iter()
            .any(|action| action.contains("M открывает поправку активной даты")));
        assert!(!windows
            .iter()
            .any(|action| action.contains("M открывает поправку")));

        assert!(mpr
            .iter()
            .any(|action| action.contains("Tab открывает две корональные панели")));
        assert!(mpr.iter().any(|action| action.contains("Проекция MPR")));
        assert!(!windows
            .iter()
            .any(|action| action.contains("Tab открывает")));

        assert!(windows
            .iter()
            .any(|action| action.contains("открыть временное меню связи")));
        assert!(mpr.iter().any(|action| action.contains("MPR: перекрестье")));
        assert!(mpr
            .iter()
            .any(|action| action.contains("Парный MPR: C включает")));
        assert!(!windows
            .iter()
            .any(|action| action.contains("MPR: перекрестье")));

        assert!(windows
            .iter()
            .any(|action| action.contains("удерживайте Alt")));
        assert!(mpr
            .iter()
            .any(|action| action.contains("Alt+ЛКМ или Alt+СКМ")));
        assert!(settings
            .iter()
            .any(|action| action.contains("Alt или Meta блокируют")));
        assert!(!viewing.iter().any(|action| action.contains("Alt+")));
        assert!(measurement
            .iter()
            .any(|action| action.contains("угол Кобба")));
    }

    #[test]
    fn search_covers_all_topics_and_shortcuts() {
        for (query, topic) in [
            ("Кобб", HelpTopic::Opening),
            ("папка", HelpTopic::Settings),
            ("архив", HelpTopic::Viewing),
            ("вне покрытия", HelpTopic::Settings),
            ("Ctrl+Enter", HelpTopic::Mpr),
            ("Alt+ЛКМ", HelpTopic::Measurement),
            ("R+H", HelpTopic::Opening),
            ("Ctrl+J", HelpTopic::Settings),
        ] {
            assert!(
                !filter_for_topic(query, topic).is_empty(),
                "{query:?} missing from all-topic search from {topic}"
            );
        }
        assert!(filter_for_topic("вне покрытия", HelpTopic::Settings)
            .iter()
            .any(|entry| entry.topic == HelpTopic::WindowsLink
                && entry.action.contains("вне покрытия")));
        assert!(filter_for_topic("Кобб", HelpTopic::Opening)
            .iter()
            .any(|entry| entry.topic == HelpTopic::Measurement));
        assert!(filter_for_topic("папка", HelpTopic::Settings)
            .iter()
            .any(|entry| entry.topic == HelpTopic::Opening));
        assert!(filter_for_topic("архив", HelpTopic::Viewing)
            .iter()
            .any(|entry| entry.topic == HelpTopic::Opening));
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
        assert_eq!(actions("КОББ"), actions("кобб"));
        assert_eq!(actions("АРХИВ"), actions("архив"));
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
