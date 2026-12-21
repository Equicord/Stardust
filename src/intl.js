function checkLocale(locale) {
    if (locale !== undefined && locale !== "en-US" && locale !== "en") throw "unsupported locale";
}

const Intl = Object.freeze({
    NumberFormat(locale, options = {}) {
        checkLocale(locale);
        if (Object.keys(options).length) throw "unsupported number format options";
        return {
            format(value) {
                const n = Number(value);
                if (!Number.isInteger(n) || n < -9007199254740991 || n > 9007199254740991) {
                    throw "expected a safe integer";
                }
                const digits = String(n < 0 ? -n : n);
                let result = n < 0 ? "-" : "";
                for (let i = 0; i < digits.length; i++) {
                    if (i > 0 && (digits.length - i) % 3 === 0) result += ",";
                    result += digits[i];
                }
                return result;
            }
        };
    },
    DateTimeFormat(locale, options = {}) {
        checkLocale(locale);
        const allowed = {
            timeZone: ["UTC", "Etc/UTC", "GMT"],
            timeZoneName: ["short", "longOffset"],
            weekday: ["long"], month: ["numeric", "2-digit", "long"],
            day: ["numeric", "2-digit"], year: ["numeric"],
            hour: ["numeric", "2-digit"], minute: ["numeric", "2-digit"],
            hour12: [true, false]
        };
        const opts = {};
        for (const key of Object.keys(options)) {
            const value = options[key];
            if (value === undefined) continue;
            if (!allowed[key]?.includes(value)) throw "unsupported date format option: " + key;
            opts[key] = value;
        }
        const date = opts.year || opts.month || opts.day;
        if (date && !(opts.year && opts.month && opts.day)) throw "incomplete date format";
        if (opts.weekday && opts.month !== "long") throw "unsupported weekday format";
        if (!!opts.hour !== !!opts.minute) throw "incomplete time format";
        function digits(n, two) {
            return two && n < 10 ? "0" + n : String(n);
        }
        function formatToParts(value) {
            const d = value === undefined ? new Date() : new Date(value);
            if (!Number.isFinite(d.getTime())) throw "invalid date";
            const parts = [];
            function add(type, text) {
                parts.push({ type, value: text });
            }
            const long = opts.month === "long";
            if (date || !opts.hour) {
                if (opts.weekday) {
                    add("weekday", ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][d.getUTCDay()]);
                    add("literal", ", ");
                }
                const month = d.getUTCMonth();
                add("month", long
                    ? ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][month]
                    : digits(month + 1, opts.month === "2-digit"));
                add("literal", long ? " " : "/");
                add("day", digits(d.getUTCDate(), opts.day === "2-digit"));
                add("literal", long ? ", " : "/");
                add("year", String(d.getUTCFullYear()));
                if (opts.hour) add("literal", long ? " at " : ", ");
            }
            if (opts.hour) {
                const hours = d.getUTCHours();
                const twelve = opts.hour12 !== false;
                add("hour", digits(twelve ? (hours % 12 || 12) : hours, !twelve || opts.hour === "2-digit"));
                add("literal", ":");
                add("minute", digits(d.getUTCMinutes(), true));
                if (twelve) {
                    add("literal", "\u202f");
                    add("dayPeriod", hours < 12 ? "AM" : "PM");
                }
            }
            if (opts.timeZoneName) {
                add("literal", opts.hour ? " " : ", ");
                add("timeZoneName", opts.timeZoneName === "short" ? "UTC" : "GMT");
            }
            return parts;
        }
        return {
            resolvedOptions() { return { locale: "en-US", timeZone: "UTC" }; },
            formatToParts,
            format(value) {
                return formatToParts(value).map(p => p.value === "\u202f" ? " " : p.value).join("");
            }
        };
    }
});
