// The tests read the Spanish texts; Node takes navigator.language from the machine's locale, so fix it.
Object.defineProperty(globalThis, 'navigator', {value: {language: 'es-ES', languages: ['es-ES']}, configurable: true, writable: true});
