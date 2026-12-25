const proxyTrap = (handler, name) => {
    const trap = handler[name];
    if (trap === undefined || trap === null) return;
    if (typeof trap !== "function") refuse("proxy trap " + name + " is not a function");
    return trap.bind(handler);
};

const deleteKey = (target, key) => {
    for (let parts = proxyParts(target); parts; parts = proxyParts(target)) {
        const trap = proxyTrap(parts[1], "deleteProperty");
        if (trap) return !!trap(parts[0], key);
        target = parts[0];
    }
    return removeField(target, key);
};
const applyDelete = (target, key) => deleteKey(target, key) || refuse("cannot delete " + key);

const copyProperties = (source, known = []) => {
    const copy = {};
    for (const key of Object.keys(source)) {
        if (!known.includes(key) && key in source) copy[key] = source[key];
    }
    return copy;
};

const defineKey = (target, key, fields) => !!defineField(target, key, fields, true);
const setKey = (target, key, value, receiver) => {
    const accessor = accessorOf(target, key);
    if (accessor) {
        if (accessor[1]) applySetter(accessor[1], receiver, value);
        return !!accessor[1];
    }
    if (!canWrite(target, key)) return false;
    if (receiver === target) {
        target[key] = value;
        return true;
    }
    const own = describeField(receiver, key);
    if (own) return !!own.writable && defineKey(receiver, key, { value });
    return defineKey(receiver, key, { value, writable: true, enumerable: true, configurable: true });
};

Object.defineProperties = function (target, properties) {
    const list = Object.keys(properties).map(key => [key, readDescriptor(properties[key])]);
    for (const [key, fields] of list) defineField(target, key, fields);
    return target;
};
Object.getOwnPropertyDescriptor = (target, key) => describeField(target, key);
Object.getOwnPropertyNames = target => fieldNames(target);
const Reflect = {
    get(target, key, receiver = target) {
        const accessor = accessorOf(target, key);
        return accessor ? applyGetter(accessor[0], receiver) : target[key];
    },
    set(target, key, value, receiver = target) {
        return setKey(target, key, value, receiver);
    },
    has: (target, key) => key in target,
    deleteProperty(target, key) {
        accessorOf(target, key);
        return deleteKey(target, key);
    },
    ownKeys: target => fieldNames(target),
    getOwnPropertyDescriptor: (target, key) => describeField(target, key),
    defineProperty: (target, key, descriptor) => defineKey(target, key, readDescriptor(descriptor))
};
