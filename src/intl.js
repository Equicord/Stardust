function checkLocale(locale) {
    if (locale === undefined) return;
    if (Array.isArray(locale)) {
        for (const item of locale) {
            if (item !== "en-US" && item !== "en") throw new RangeError("unsupported locale");
        }
        return;
    }
    if (locale !== "en-US" && locale !== "en") throw new RangeError("unsupported locale");
}

function checkOptions(options) {
    if (options === undefined) return {};
    if (options === null || typeof options !== "object" && typeof options !== "function") {
        throw new TypeError("expected options object");
    }
    return options;
}

function digitOption(value) {
    const n = Math.floor(Number(value));
    if (!Number.isFinite(n) || n < 0 || n > 20) throw new RangeError("invalid fraction digits");
    return n;
}

const Intl = Object.freeze({
    NumberFormat(locale, options) {
        checkLocale(locale);
        const given = checkOptions(options);
        const allowed = ["minimumFractionDigits", "maximumFractionDigits", "useGrouping"];
        const opts = {};
        for (const key of Object.keys(given)) {
            const value = given[key];
            if (value === undefined) continue;
            if (!allowed.includes(key)) throw new RangeError("unsupported number format options");
            opts[key] = value;
        }
        if (opts.useGrouping !== undefined && typeof opts.useGrouping !== "boolean") {
            throw new RangeError("unsupported number format options");
        }
        const min = opts.minimumFractionDigits === undefined ? 0 : digitOption(opts.minimumFractionDigits);
        const max = opts.maximumFractionDigits === undefined ? Math.max(min, 3) : digitOption(opts.maximumFractionDigits);
        if (min > max) throw new RangeError("invalid fraction digits");
        const grouping = opts.useGrouping !== false;
        return {
            format(value) {
                const n = Number(value);
                if (Number.isNaN(n)) return "NaN";
                if (!Number.isFinite(n)) return n < 0 ? "-∞" : "∞";
                const neg = n < 0 || Object.is(n, -0);
                const abs = neg ? -n : n;
                if (abs >= 1e21) throw new RangeError("number out of range");
                const fixed = abs.toFixed(max);
                const dot = fixed.indexOf(".");
                const whole = dot < 0 ? fixed : fixed.slice(0, dot);
                let frac = dot < 0 ? "" : fixed.slice(dot + 1);
                while (frac.length > min && frac.endsWith("0")) frac = frac.slice(0, -1);
                let result = neg ? "-" : "";
                if (grouping) {
                    for (let i = 0; i < whole.length; i++) {
                        if (i > 0 && (whole.length - i) % 3 === 0) result += ",";
                        result += whole[i];
                    }
                } else {
                    result += whole;
                }
                return frac ? result + "." + frac : result;
            }
        };
    },
    DateTimeFormat(locale, options) {
        checkLocale(locale);
        const given = checkOptions(options);
        const allowed = {
            timeZone: ["UTC", "Etc/UTC", "GMT"],
            timeZoneName: ["short", "shortOffset", "longOffset"],
            weekday: ["long"], month: ["numeric", "2-digit", "long"],
            day: ["numeric", "2-digit"], year: ["numeric"],
            hour: ["numeric", "2-digit"], minute: ["numeric", "2-digit"],
            second: ["numeric", "2-digit"],
            hour12: [true, false]
        };
        const opts = {};
        for (const key of Object.keys(given)) {
            const value = given[key];
            if (value === undefined) continue;
            if (!allowed[key]?.includes(value)) throw new RangeError("unsupported date format option: " + key);
            opts[key] = value;
        }
        const date = opts.year || opts.month || opts.day;
        if (date && !(opts.year && opts.month && opts.day)) throw new RangeError("incomplete date format");
        if (opts.weekday && opts.month !== "long") throw new RangeError("unsupported weekday format");
        if (!!opts.hour !== !!opts.minute) throw new RangeError("incomplete time format");
        if (opts.second && !opts.hour) throw new RangeError("incomplete time format");
        function digits(n, two) {
            return two && n < 10 ? "0" + n : String(n);
        }
        function formatToParts(value) {
            const d = value === undefined ? new Date() : new Date(value);
            if (!Number.isFinite(d.getTime())) throw new RangeError("invalid date");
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
                if (opts.second) {
                    add("literal", ":");
                    add("second", digits(d.getUTCSeconds(), true));
                }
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

if (!Date.prototype) new Date(0);
const dateTime = Date.prototype.getTime;
const dateFormat = Intl.DateTimeFormat;
const numberFormat = Intl.NumberFormat;

function formatDate(receiver, locale, options, needDate, needTime) {
    const ms = dateTime.bind(receiver)();
    if (!Number.isFinite(ms)) return "Invalid Date";
    const given = checkOptions(options);
    const opts = {};
    for (const key of Object.keys(given)) {
        if (given[key] !== undefined) opts[key] = given[key];
    }
    const hasDate = opts.weekday || opts.year || opts.month || opts.day;
    const hasTime = opts.hour || opts.minute || opts.second;
    if (!hasDate && !hasTime) {
        if (needDate) {
            opts.year = "numeric";
            opts.month = "numeric";
            opts.day = "numeric";
        }
        if (needTime) {
            opts.hour = "numeric";
            opts.minute = "2-digit";
            opts.second = "2-digit";
        }
    } else if (needDate && !needTime && !hasDate) {
        opts.year = "numeric";
        opts.month = "numeric";
        opts.day = "numeric";
    } else if (!needDate && needTime && !hasTime) {
        opts.hour = "numeric";
        opts.minute = "2-digit";
        opts.second = "2-digit";
    }
    return dateFormat(locale, opts).format(ms);
}

Date.prototype.toLocaleString = function (locale, options) {
    return formatDate(this, locale, options, true, true);
};
Date.prototype.toLocaleDateString = function (locale, options) {
    return formatDate(this, locale, options, true, false);
};
Date.prototype.toLocaleTimeString = function (locale, options) {
    return formatDate(this, locale, options, false, true);
};
Number.prototype.toLocaleString = function (locale, options) {
    if (typeof this !== "number") throw new TypeError("expected a number");
    return numberFormat(locale, options).format(this);
};
