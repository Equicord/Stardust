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
