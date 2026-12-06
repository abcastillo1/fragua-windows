//! Security audit (native): Fragua drives Claude Code through an offensive audit of the
//! project, the way a senior pentester would, not a pattern scanner. What makes it find what
//! common tools miss is the method encoded here:
//!
//! - a recon map of the attack surface first (entry points, trust boundaries, money flows);
//! - one subagent per attack family in parallel, each with its own playbook ([`FAMILIES`]),
//!   tracing source → sink across files instead of matching single lines;
//! - business-logic and race-condition hunting (balances, idempotency, callbacks), where
//!   SAST is blind;
//! - adversarial verification: every candidate is attacked by a second agent that tries to
//!   refute it (a guard elsewhere, a middleware, a DB constraint);
//! - variant analysis (each confirmed bug is searched for everywhere else, and in git history)
//!   and attack chains (several "lows" that together are a "critical");
//! - real tools when installed (semgrep, gitleaks, osv-scanner, trivy, npm/pnpm audit), never
//!   installed by us;
//! - structured output in `hallazgos-seguridad/` (one file per finding + `hallazgos.json`).
//!
//! A project adds its own traps and history in `.fragua/auditoria.md` (read every run).

use std::path::Path;

use serde::Deserialize;

/// What to audit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    /// The whole repository.
    Full,
    /// What changed against the main branch (and what calls it).
    Changes,
    /// What is published (webs, APIs, subdomains), seen passively from outside and checked against the code.
    External,
}

/// Where findings go, relative to the project folder.
pub const OUT_DIR: &str = "hallazgos-seguridad";
/// The project's own catalog, relative to the project folder.
pub const PROJECT_CATALOG: &str = ".fragua/auditoria.md";

/// Attack families: (name, playbook). Each one becomes a subagent.
pub const FAMILIES: &[(&str, &str)] = &[
    (
        "Arquitectura y fronteras de confianza",
        "Fallas de diseño que ningún escáner de líneas ve.\n\
         - Servicios internos (APIs, colas, bases, paneles, microservicios) alcanzables sin pasar por el gateway o el control de auth; confianza implícita entre servicios (\"si viene de la red interna es seguro\").\n\
         - Decisiones de seguridad tomadas en el cliente (app, frontend) y no repetidas en el servidor.\n\
         - Un único secreto o cuenta con poder total (clave maestra compartida entre servicios/entornos, usuario de base con todos los permisos).\n\
         - Flujos de dinero o de identidad que dependen de un orden de llamadas que el cliente puede alterar.\n\
         - Puntos únicos de falla: qué pasa si el proveedor, la cola o la base fallan a mitad de una operación (¿queda dinero en el limbo, se reintenta sin control?).\n\
         - Entornos mezclados: staging con datos o credenciales de producción, flags que activan modos inseguros.",
    ),
    (
        "Backdoors y código malicioso",
        "- Rutas, parámetros o headers ocultos que saltan la autenticación (`?debug=`, `x-admin`, usuario o contraseña maestra, `if user == '...'`, bypass por IP o por entorno).\n\
         - Credenciales o tokens hardcodeados que dan acceso, cuentas de prueba vivas, endpoints de \"soporte\" sin auth.\n\
         - Código ofuscado, `eval`/`Function`/`exec` de cadenas que vienen de red, base64/hex decodificado y ejecutado, descargas y ejecución en tiempo de arranque.\n\
         - Exfiltración: envíos de datos o variables de entorno a dominios no esperados, webhooks a terceros, logs que se mandan fuera.\n\
         - Bombas lógicas (condiciones por fecha, por usuario, por monto), comisiones o redondeos desviados a una cuenta fija.\n\
         - Dependencias con `postinstall`/`preinstall` o código que no corresponde al paquete; commits recientes que tocan auth o dinero con mensajes que no lo dicen (`git log -p`).",
    ),
    (
        "Credenciales y cuentas",
        "- Contraseñas: hash débil o sin sal, política inexistente, comparación no constante, contraseñas por defecto, guardadas en texto o reversibles.\n\
         - Fuerza bruta y credential stuffing: login, PIN, OTP, recuperación sin límite por cuenta y por IP, sin bloqueo ni retardo, respuestas que distinguen usuario inexistente.\n\
         - Toma de cuentas: cambio de correo/teléfono sin reautenticar, recuperación que confía en datos públicos, sesiones que no se cierran al cambiar contraseña.\n\
         - Claves de API y tokens de servicio: sin rotación, con más permisos de los necesarios, compartidos entre clientes, que no expiran.",
    ),
    (
        "Lógica de negocio y dinero",
        "Saldos, pagos, recargas, comisiones, reembolsos, límites, transiciones de estado.\n\
         - Carreras / TOCTOU: leer saldo → validar → descontar en pasos separados sin UPDATE atómico (`SET saldo = saldo - x WHERE saldo >= x`), sin bloqueo (`SELECT … FOR UPDATE`), sin transacción o con aislamiento insuficiente. Dos peticiones en paralelo gastan dos veces.\n\
         - Idempotencia: reintentos del cliente, del proveedor o de la cola que duplican una venta o un abono; falta de clave idempotente o de UNIQUE en la referencia externa.\n\
         - Montos: negativos, cero, decimales con float, redondeos que regalan centavos, moneda distinta, monto o comisión que vienen del cliente en vez de calcularse en el servidor.\n\
         - Estados: saltar de `pendiente` a `pagado` sin pasar por la confirmación real; confirmar dos veces; revertir algo ya liquidado; reembolsar más de lo cobrado.\n\
         - Límites diarios / por usuario que se esquivan en paralelo o cambiando un parámetro.\n\
         - Respuestas de proveedores: ¿se confía en un campo (monto, estado) que el proveedor no firma? ¿Qué pasa con timeouts y respuestas ambiguas (se cobra y no se entrega, o al revés)?",
    ),
    (
        "Webhooks, callbacks e integraciones",
        "- Webhooks sin verificación de firma/HMAC, comparación no constante en tiempo, secreto compartido débil o en el repo.\n\
         - Replays: sin timestamp ni nonce; el mismo evento aplicado dos veces.\n\
         - URLs de confirmación o callback (`confirmUrl`, `callbackUrl`, `returnUrl`, `notifyUrl`) que manda el cliente o que salen de la base: SSRF y confirmaciones falsas.\n\
         - IP allowlist de proveedores basada en `X-Forwarded-For` falsificable.\n\
         - Parseo de respuestas XML/SOAP (XXE, entidades externas), JSON con campos inesperados que sobreescriben otros.\n\
         - Credenciales de terceros en logs, en respuestas o en el frontend.",
    ),
    (
        "Autorización (IDOR/BOLA/BFLA)",
        "- Cada ruta que recibe un id (params, query, body, headers): ¿verifica que el recurso pertenece al usuario/empresa del token? Revisar también update, delete, export, descarga de archivos.\n\
         - Rutas de admin o internas sin rol, o con el rol verificado solo en el frontend.\n\
         - Mass assignment: el body se pasa entero al ORM y permite cambiar `role`, `saldo`, `empresa_id`, `verificado`, `comision`.\n\
         - Aislamiento entre empresas/tenants: filtros que faltan en listados, reportes, búsquedas, websockets.\n\
         - Middlewares aplicados a un router pero no a otro montado en otra ruta; rutas nuevas que olvidaron el guard.",
    ),
    (
        "Autenticación y sesiones",
        "- JWT: `alg: none`, algoritmo no fijado, secreto débil o en el repo, sin `exp`, sin verificar `aud`/`iss`, aceptar tokens de otro entorno.\n\
         - Refresh tokens reutilizables, que no se revocan al cambiar contraseña, logout que no invalida.\n\
         - Recuperación de contraseña: token predecible, sin expiración, reutilizable, enviado en la URL a terceros, enumeración de usuarios.\n\
         - OTP/PIN: sin límite de intentos, sin expiración, comparable por fuerza bruta, devuelto en la respuesta, distinto flujo que lo salta.\n\
         - MFA o verificación saltable llamando directamente al endpoint del paso siguiente.",
    ),
    (
        "Entrada, proxy y bordes",
        "- Rutas protegidas por comparación sensible a mayúsculas mientras el router no lo es (`/Admin` vs `/admin`), barra final, `%2e`, doble codificación, `;`, rutas con punto.\n\
         - Confianza en `X-Forwarded-For`, `X-Real-IP`, `Host`, `X-Original-URL`, `X-HTTP-Method-Override` para rate limit, allowlist o enlaces.\n\
         - CORS que refleja el Origin con credenciales; CSRF en endpoints con cookies.\n\
         - Proxies/gateways que reescriben rutas y dejan un backend accesible sin el control del proxy.",
    ),
    (
        "Inyección y SSRF",
        "- SQL: concatenación o template strings en queries, `raw`/`query` del ORM, ORDER BY/LIMIT/columnas desde el usuario.\n\
         - NoSQL: operadores (`$ne`, `$gt`, `$where`) desde el body.\n\
         - Comandos: `exec`/`spawn` con shell e interpolación; nombres de archivo en comandos.\n\
         - Path traversal en descargas/subidas/plantillas; zip slip.\n\
         - SSRF: cualquier URL que venga del usuario o de la base (avatares, importaciones, webhooks configurables, previews) — metadata `169.254.169.254`, servicios internos, redirecciones, DNS rebinding.\n\
         - Plantillas (SSTI), XXE, deserialización insegura, prototype pollution (merge profundo con input), ReDoS, inyección en headers y logs.",
    ),
    (
        "Exposición de datos, KYC y archivos",
        "- Enumeración de usuarios/documentos: respuestas o tiempos distintos en login, registro, recuperación, validación de cédula/KYC.\n\
         - Respuestas que devuelven el objeto completo (hash de contraseña, tokens, datos de otros), errores con stack/SQL.\n\
         - Buckets o carpetas públicas, URLs prefirmadas de larga duración, nombres de archivo predecibles para documentos KYC, rutas de archivos sin auth.\n\
         - PII y secretos en logs, en analytics, en mensajes de error al cliente.",
    ),
    (
        "Secretos, criptografía y configuración",
        "- Claves, tokens, contraseñas en el código, `.env` versionados, y en el historial de git (`git log -p -S`), aunque ya se hayan borrado.\n\
         - TLS sin verificar (`rejectUnauthorized: false`, `verify=False`), md5/sha1 para contraseñas, ECB, IV fijo, aleatoriedad no criptográfica para tokens.\n\
         - Modo debug, consolas de admin, Swagger/GraphiQL expuestos en producción, credenciales por defecto.",
    ),
    (
        "Cadena de suministro e infraestructura",
        "- Dependencias con CVE explotables en el uso real (no solo listadas): `pnpm audit`/`npm audit`/`osv-scanner` si están.\n\
         - Paquetes sospechosos o typosquatting, scripts `postinstall`, dependencias desde git sin fijar.\n\
         - CI: GitHub Actions sin fijar por SHA, `pull_request_target` con checkout del PR, secretos expuestos a forks.\n\
         - Dockerfile como root, secretos en capas, puertos y servicios internos expuestos, IaC permisiva.",
    ),
    (
        "Abuso, límites y colapso",
        "Encontrar en el código qué tumbaría o forzaría el sistema; se demuestra por análisis o en local, nunca con carga contra un servidor real.\n\
         - Sin rate limit en login, OTP, SMS/correo (SMS pumping), registro, endpoints caros sin autenticación.\n\
         - Paginación sin límite, exportaciones masivas, subidas sin tamaño máximo, zip bombs, regex catastróficas.\n\
         - Colas y jobs que un usuario puede inundar; consultas N+1 o sin índice disparables desde una ruta pública.\n\
         - Fallos que dejan el sistema en estado inconsistente (excepción a mitad de una operación sin rollback), recursos que no se liberan (conexiones, archivos, locks).",
    ),
    (
        "Aplicaciones de escritorio",
        "Electron, Tauri, .NET/WPF/WinForms, Java, Qt, Rust/C/C++ nativo, apps de bandeja y servicios del sistema. El objetivo: ejecutar código en la máquina del usuario, escalar privilegios o robar lo que la app guarda.\n\
         - Electron: `nodeIntegration` activo, `contextIsolation`/`sandbox` apagados, contenido remoto o HTML de usuario cargado en una ventana con poderes, `preload` que expone `ipcRenderer`/`fs`/`child_process` enteros, handlers IPC que confían en el renderer sin validar, `shell.openExternal`/`openPath` con URLs o rutas no confiables, `webview` sin restricciones, navegación y `window.open` sin filtro.\n\
         - Tauri: allowlist/capabilities amplias (shell, fs, http con scope `**`), comandos `invoke` que reciben rutas o comandos sin validar.\n\
         - Actualizador: descarga por HTTP, sin firma o con verificación que se salta, URL del feed configurable, reemplazo del ejecutable con permisos de escritura para cualquiera. Instalador que deja carpetas escribibles en Program Files/ProgramData.\n\
         - Carga de código: DLL hijacking / orden de búsqueda (DLLs cargadas por nombre desde la carpeta de trabajo o del documento), rutas sin comillas en servicios, plugins o scripts cargados desde carpetas escribibles por el usuario, `LD_PRELOAD`/`DYLD_*`.\n\
         - Superficie local: servidores en `localhost`, named pipes, sockets o puertos de depuración sin autenticación (cualquier web visitada puede hablarles: CSRF y DNS rebinding contra localhost), protocolos personalizados (`miapp://`) y asociaciones de archivo que ejecutan acciones con parámetros del enlace o del archivo.\n\
         - Archivos no confiables: abrir un documento, proyecto, imagen o archivo de configuración malicioso que ejecuta comandos (tareas, hooks, macros, rutas a ejecutables), path traversal al extraer, deserialización.\n\
         - Terminales y shells: comandos armados con interpolación, secuencias de escape de terminal que inyectan comandos o engañan al usuario, variables de entorno heredadas.\n\
         - Privilegios: servicios o helpers que corren como SYSTEM/root y aceptan órdenes de usuarios sin privilegios, archivos temporales predecibles (symlink/TOCTOU), elevación sin validar quién la pide.\n\
         - Secretos locales: contraseñas, tokens o claves en texto plano en archivos, registro, logs o configuración, en vez del almacén del sistema (Credential Manager, Keychain, libsecret); claves de API embebidas en el binario.",
    ),
    (
        "Aplicaciones móviles",
        "Android, iOS, Flutter, React Native. Asume que el atacante descompila la app y controla su propio teléfono.\n\
         - Secretos en la app (claves de API con poder, credenciales de servicios, firmas de webhooks, claves de cifrado) y endpoints ocultos que el backend no protege porque \"solo la app los conoce\".\n\
         - Decisiones de seguridad en el cliente: montos, límites, roles, validación de OTP, comprobación de root/jailbreak o de integridad usada como única barrera; el backend debe repetir todo.\n\
         - Android: componentes exportados (activities, services, receivers, providers) sin permiso, intents y PendingIntents mutables, deep links / App Links que ejecutan acciones o abren URLs sin validar, WebViews con `addJavascriptInterface`, `setAllowFileAccess`, JavaScript sobre contenido no confiable, FileProvider con rutas amplias.\n\
         - iOS: URL schemes y universal links que disparan acciones, excepciones de ATS, datos sensibles fuera del Keychain, pasteboard.\n\
         - Almacenamiento: tokens y datos en SharedPreferences/UserDefaults/SQLite sin cifrar, respaldos habilitados, logs con datos.\n\
         - Backends móviles: reglas de Firebase/Firestore/Supabase/S3 abiertas, claves de servicio en la app, funciones cloud sin auth, notificaciones push falsificables.\n\
         - Comunicación: sin TLS o validación de certificado desactivada; la falta de pinning solo cuenta si habilita un ataque concreto.",
    ),
    (
        "Bots, agentes de IA, automatizaciones y conexiones del workspace",
        "Todo lo que actúa solo y tiene llaves: bots de WhatsApp/Telegram/Slack, asistentes y agentes con IA, servidores MCP, hooks, cron, scripts de instalación, n8n/Zapier, integraciones de CI.\n\
         - Bots: ¿quién puede darles órdenes? (cualquiera que les escriba, un grupo, un número sin verificar); comandos que ejecutan shell, consultas o acciones de dinero con texto del mensaje; tokens del bot en el código, en scripts o en logs; webhooks del bot sin verificar el origen.\n\
         - Agentes y funciones con IA: **prompt injection** desde datos que controla un tercero (mensajes de chat, correos, tickets, páginas web, documentos, respuestas de APIs, nombres de archivo, comentarios de código) que llevan al agente a usar sus herramientas: ejecutar comandos, mover dinero, enviar datos fuera, cambiar configuración. Rastrea qué herramientas tiene cada agente y si hay confirmación humana antes de lo irreversible.\n\
         - Configuración de agentes en el workspace: `.mcp.json`, `.claude/settings*.json` (permisos amplios, hooks que ejecutan scripts), `CLAUDE.md`/instrucciones que un tercero podría modificar, servidores MCP de terceros con acceso a secretos o a la red.\n\
         - Scripts y automatizaciones: `curl | bash` desde URLs que no controlamos, scripts que guardan o imprimen credenciales, cron/systemd con rutas escribibles, tareas que corren como root con entradas externas.\n\
         - Credenciales de las conexiones: llaves SSH, tokens de nube, de GitHub, de bases, de proveedores guardados en el workspace o en el home; qué alcanzaría quien obtenga cada uno (movimiento lateral entre servidores y proyectos).",
    ),
    (
        "JavaScript / TypeScript / Node (stack principal)",
        "El tipo de TypeScript desaparece en ejecución: en cada frontera (body, query, params, headers, webhooks, mensajes de cola, respuestas de APIs, archivos, env) lo que llega es un `any` real, no lo que dice la interfaz. Audita como si no hubiera tipos.\n\
         - **Prototype pollution:** `merge`/`extend`/`assign` recursivos, `lodash.merge`, `deepmerge`, parseo de query (`qs`), spreads sobre JSON del usuario con claves `__proto__`/`constructor`/`prototype`; sigue el gadget hasta auth bypass, RCE o cambio de flags. Es de los 0-days más comunes y dañinos en Node.\n\
         - **Confusión de tipos / validación ausente:** se confía en que el body cumple la interfaz sin validar en runtime (sin zod/joi/class-validator, o validando y luego usando el objeto crudo); un array donde se espera string (`?id[]=`), un objeto donde se espera id, `$ne`/`$gt` a Mongo (NoSQL injection), número como string que rompe comparaciones.\n\
         - **Inyección:** template strings en SQL (`knex.raw`, `sequelize.query`, `prisma.$queryRawUnsafe`, TypeORM `query`), `child_process.exec`/`execSync` con interpolación (usa `execFile`), `eval`/`new Function`/`vm`/`vm2` (escapes conocidos), `require()` dinámico, SSTI en plantillas (pug, ejs, handlebars con helpers).\n\
         - **Express/Nest/Fastify:** orden de middlewares (un guard que se monta después de la ruta no protege), rutas sin el guard, `app.use` global que no cubre un router montado aparte, body parser sin límite, `trust proxy` mal puesto (spoof de IP), CORS con `origin: true` y credenciales, errores que devuelven el stack.\n\
         - **ORM:** mass assignment (pasar el body entero a `create`/`update`/`save`), `where` construido con input, `select`/`include` que filtran campos sensibles, raw queries.\n\
         - **Auth:** `jsonwebtoken` sin fijar `algorithms`, secreto débil, `none`, no verificar `exp`/`aud`; comparación de tokens o firmas con `==` (no `timingSafeEqual`); sesiones que no se invalidan.\n\
         - **ReDoS:** regex con backtracking catastrófico sobre input del usuario (validadores de email caseros, `.*` anidados).\n\
         - **SSRF / path traversal:** `fetch`/`axios`/`http` con URL del usuario (webhooks, avatares, imports), `path.join` con `../`, `fs` con nombre de archivo del usuario, `res.sendFile`/`express.static` mal acotado, zip slip.\n\
         - **Cadena de suministro npm:** `postinstall`/`preinstall` maliciosos, dependency confusion (un `@scope/paquete` interno publicado en el registro público), typosquatting, paquetes desde git sin fijar, `npm`/`pnpm` scripts. Revisa el lockfile.\n\
         - **Async/condiciones de carrera:** `await` olvidado (promesa sin esperar deja el flujo sin la verificación), estado compartido entre peticiones en módulos singleton, dos peticiones casi simultáneas sobre el saldo sin transacción atómica.\n\
         - **Frontend/TS en el cliente:** claves y endpoints en el bundle, `dangerouslySetInnerHTML`/`v-html`/`innerHTML` con dato no sanado (XSS), `postMessage` sin verificar origen, tokens en `localStorage`, lógica de precios o permisos solo en el cliente.\n\
         - **Deno/Bun/Edge/serverless:** permisos de la función, inyección por el evento, variables de entorno expuestas.",
    ),
    (
        "Ataques raros, avanzados y exóticos (el techo, no el piso)",
        "Los estándares son el mínimo. Aquí está lo que casi nadie revisa y lo que más duele. Busca activamente estas clases donde el stack las permita:\n\
         - **HTTP request smuggling / desync** (CL.TE, TE.CL, CL.CL, TE.TE) entre proxy/CDN/balanceador y backend; envenenamiento de cola de peticiones, saltarse el WAF o el auth del proxy.\n\
         - **Web cache poisoning y cache deception**: headers no clave que envenenan la caché, servir contenido privado desde una URL que la caché guarda como pública.\n\
         - **Parser differentials / confusión de parseo**: dos componentes interpretan distinto el mismo JSON/XML/URL/multipart/content-type (clave duplicada, charset, comentarios), y la validación mira uno pero actúa el otro.\n\
         - **Unicode y normalización**: normalización NFC/NFKC que colapsa caracteres distintos en el mismo (homoglifos en usuarios/dominios/rutas), case-folding del turco, truncado que parte un multibyte, bytes de ancho cero, bidi/RTL override en nombres y en código (trojan source), punycode.\n\
         - **Deserialización con cadenas de gadgets** (Java/.NET/PHP/Python pickle/Ruby/Node), prototype pollution que escala a RCE o a saltar auth por un gadget, YAML/Marshal inseguro.\n\
         - **Criptografía rota en detalle**: padding oracle, bit-flipping sobre CBC, nonce repetido en GCM/CTR, hash length-extension, firmas que no cubren todo el mensaje, confusión de algoritmo en JWT (RS256→HS256 con la pública como secreto, `jku`/`jwk`/`kid` inyectables, `kid` con path traversal o SQLi), comparación de MAC no constante.\n\
         - **OAuth/OIDC/SAML/SSO**: redirect_uri laxo, robo de `code`, falta de `state` (CSRF de login), confusión de `aud`/`iss`, XML signature wrapping en SAML, IdP-mixup, `nonce` ausente.\n\
         - **Condiciones de carrera finas**: ventana single-packet / last-byte sync para forzar simultaneidad, TOCTOU en sistema de archivos (symlink, `/proc`), doble gasto por reintento, límite que se pasa en paralelo.\n\
         - **Canales laterales y de tiempo**: comparación de secretos dependiente de datos, tamaño/tiempo de respuesta que filtra existencia o contenido, oráculos por mensajes de error, compresión + secreto (BREACH/CRIME) en respuestas.\n\
         - **Inyecciones de segundo orden y en sitios olvidados**: payload que se guarda y detona después, log injection que escala, CSV/formula injection en exportaciones, inyección en plantillas de correo, SSTI, XSLT, LDAP, inyección en encabezados y en el propio motor de búsqueda/ORM.\n\
         - **SSRF avanzada**: DNS rebinding, redirecciones, `gopher://`/`dict://`/`file://`, IPv6 y notaciones raras de IP, saltos a metadata de nube (IMDSv1), a sockets internos.\n\
         - **Cadena de suministro profunda**: dependency confusion (paquete interno publicado afuera), typosquatting, lockfile envenenado, scripts de postinstall, `pull_request_target` en CI con checkout del PR, cache de CI envenenada, firma de artefactos ausente.\n\
         - **Específicos del stack si aplican**: GraphQL (introspección, batching/aliasing para DoS o fuerza bruta, inyección por campos), gRPC/protobuf, WebSocket sin auth por mensaje, Web3/contratos (reentrancia, oráculos, overflow), colas (mensajes falsificables), serverless (event injection, permisos de la función).\n\
         - **Antipatrones de IA/agente**: inyección de prompt indirecta que llega a herramientas peligrosas, exfiltración por el canal de salida, confused deputy del agente con credenciales amplias.\n\
         Si el proyecto usa algo que no está aquí, investiga sus ataques conocidos específicos. Un hallazgo exótico pero real y demostrado vale oro.",
    ),
    (
        "Memoria y código nativo",
        "C, C++, Rust con `unsafe`, FFI, Go con cgo, parsers propios. Donde entra dato no confiable (red, archivos, IPC, terminal, portapapeles):\n\
         - desbordamientos de buffer, enteros que se desbordan antes de reservar o indexar, use-after-free, doble liberación, lecturas fuera de rango;\n\
         - `unsafe` que rompe invariantes (`from_raw_parts` con largos del usuario, transmute, punteros que sobreviven a su dueño), FFI con tamaños o vidas incorrectas;\n\
         - formatos de cadena, `system()`/`popen` con datos externos;\n\
         - pánicos o recursión sin límite que tumban el proceso con una entrada (DoS).",
    ),
];

/// Active-but-safe external testing, shared by every scope (the full audit offers it, the
/// external one is mostly this). Offensive enough to prove the hole, never to take control.
const EXTERNAL: &str = "## Prueba externa ofensiva (activa pero segura, solo con autorización)\n\
     El objetivo es **probar** que el hueco existe, como un atacante que lanza el exploit, pero **deteniéndote en la prueba mínima**: nunca tomar \
     control, nunca causar daño. Esto es distinto a un escaneo ciego: cada prueba sale de una hipótesis que ya rastreaste en el código, y la \
     lanzas para confirmarla, no para \"ver qué pega\".\n\
     **Origen del tráfico (clave):** esta prueba corre en MI máquina local, detrás de MI VPN; todas las peticiones salen de mi IP/VPN. \
     **Jamás** enrutes los ataques a través de un servidor nuestro, del VPS donde vive el código, ni de ningún tercero: eso haría que bloqueen la IP \
     del servidor y anula la VPN. Si por algún motivo estuvieras ejecutándote dentro de un servidor y no en mi máquina, **no lances ninguna petición \
     activa**: avísame para correrla en local.\n\
     **Antes de tocar la red:** busca en el código y la configuración los dominios, URLs de APIs, buckets y apps publicadas, y pregúntame con la \
     herramienta de preguntas cuáles son nuestros, cuáles son de **pruebas/staging** (prefiérelos siempre) y cuáles **autorizo probar activamente**, \
     más las **cuentas de prueba** que me pertenecen para usar (selección múltiple, con «ninguno» como opción). Sin mi respuesta, ninguna petición. \
     Solo esos dominios y sus subdominios; jamás terceros ni proveedores.\n\
     **Reglas de combate (inviolables):**\n\
     - **No tomar control ni persistir:** nada de webshells, crear usuarios, subir archivos que queden, cambiar configuración, instalar nada, \
     moverte a otro sistema. En cuanto una respuesta confirma el hueco, **paras**: no escalas, no saqueas, no pivotas.\n\
     - **No tocar datos ni dinero reales:** trabaja con tus propias cuentas de prueba y recursos que tú creaste. Para confirmar un IDOR, accede a \
     **otro recurso tuyo de prueba**, no al de un cliente real; para una transacción, montos mínimos entre tus cuentas de prueba, y pregúntame \
     antes. Nunca leas ni extraigas datos personales de terceros: con ver que **una** fila ajena asoma (o el status o largo de la respuesta) basta.\n\
     - **No destruir ni degradar:** nada de DELETE/DROP, borrar, sobrescribir, ni DoS, inundación, fuzzing masivo o fuerza bruta a escala. \
     Una prueba de inyección usa un payload inocuo que demuestra la ejecución sin dañar (`SLEEP` corto, un `id`, un marcador, una colisión de \
     tiempo controlada), no `DROP TABLE` ni `rm`.\n\
     - **Despacio y una a la vez:** peticiones secuenciales a ritmo humano (una cada uno o dos segundos), nunca en paralelo contra producción.\n\
     - **Alertas (no evadir, avisar):** muchas de estas pruebas pueden disparar alarmas en el objetivo (WAF, IDS, logs, detección de fraude del \
     proveedor de pagos, alertas de login fallido o de rate-limit). Eso es normal y hasta útil: confirma que la detección funciona. **No ocultes \
     ni evadas la detección** (eso es de atacante real); al revés: antes de la tanda activa dime qué pruebas podrían levantar alarma para que yo \
     coordine con quien vigila o ponga la IP de prueba en lista blanca, prefiere staging para lo ruidoso, y anota en `EXTERNO.md` qué prueba \
     habría disparado qué alerta y **si el sistema realmente la registró o la bloqueó** (un ataque que no deja rastro ni alerta es, en sí, un \
     hallazgo: falta de detección).\n\
     - **Para y pregúntame** antes de cualquier cosa escrita (POST/PUT/DELETE) sobre producción, antes de un payload que pudiera cambiar estado, y \
     ante cualquier duda de si algo es destructivo o irreversible. Si un hueco solo se probaría cruzando una de estas líneas, no lo cruces: \
     déjalo **Confirmado** por código con el exploit exacto escrito, listo para lanzar en staging.\n\
     **Qué probar (siempre naciendo de una hipótesis del código y cruzándolo con él):**\n\
     - **Autorización (IDOR/BOLA):** con dos cuentas de prueba tuyas, pide con la sesión de A el recurso de B (ids en ruta, query, body); confírmalo \
     con que devuelve el dato de B, y paras.\n\
     - **Autenticación:** llega a un endpoint que debería pedir sesión o rol sin tenerlo; manipula tu propio JWT (alg none, exp vencido) contra un \
     endpoint de prueba; comprueba si un paso (OTP, MFA) se salta llamando directo al siguiente, con tu cuenta.\n\
     - **Inyección:** payload de prueba de tiempo o eco (no destructivo) donde el código sugiere SQL/NoSQL/comando/plantilla sin sanear; SSRF \
     apuntando a un recolector tuyo (un webhook de prueba) o a un host inofensivo, nunca a metadata de nube real sin pedírmelo.\n\
     - **Lógica y dinero (solo en staging o con mi OK):** carrera sobre el saldo con dos peticiones casi simultáneas entre tus cuentas, reuso de un \
     webhook o de un token idempotente, montos negativos, saltos de estado.\n\
     - **Exposición:** comprueba (no adivines) las rutas que el código o los bundles mencionan: `.git/`, `.env`, respaldos, Swagger/GraphQL con \
     introspección, paneles, source maps; toma de subdominio sobre un CNAME muerto nuestro.\n\
     **Qué mirar también, pasivo (lo que ve cualquiera):** JavaScript y source maps publicados, headers, certificado TLS, DNS (A, CNAME, MX, TXT, \
     SPF/DMARC), Certificate Transparency (`crt.sh`), Wayback; la app móvil o el instalador si están en el repo o en un release, en estático.\n\
     Herramientas: con `curl`/peticiones puntuales basta; si usas una automatizada (`ffuf`, `nuclei`…), solo en modo no agresivo, sobre staging y \
     con mi OK. Y cruza siempre lo de afuera con el código:\n\
     - JavaScript y source maps publicados: claves y tokens, endpoints internos u ocultos, rutas de admin, flags de debug, lógica de precios o \
     permisos en el cliente, URLs de staging, comentarios; por cada endpoint encontrado, busca en el código si está protegido.\n\
     - Lo que se publicó por error: `.git/`, `.env`, respaldos, `phpinfo`, paneles, Swagger/GraphQL con introspección, consolas de debug, listados \
     de directorio; solo comprobando las rutas que el código o la configuración mencionan, no adivinando.\n\
     - Subdominios (Certificate Transparency y DNS): entornos de staging o de desarrollo expuestos, versiones viejas de la API, y **toma de \
     subdominio** (CNAME a un servicio de nube o SaaS que ya no existe).\n\
     - Correo: SPF/DMARC débiles o ausentes que permiten suplantar el dominio para phishing a clientes o empleados.\n\
     - Diferencias entre lo publicado y el código: rutas que existen afuera y no en el repo (código viejo desplegado), versiones de \
     frameworks visibles con CVE explotables en su uso real, configuración de producción distinta a la del repo.\n\
     - Headers y TLS solo si habilitan un ataque concreto (CORS con credenciales que refleja el origen, cookies de sesión sin `Secure`/`HttpOnly` \
     en un flujo robable, falta de HSTS en un login).\n\
     Anota cada petición hecha (URL y hora) en `hallazgos-seguridad/EXTERNO.md` junto con lo encontrado.\n\n";

/// The instructions Claude gets for an audit of `project` (folder `dir`). `project_catalog`:
/// the contents of the project's `.fragua/auditoria.md`, if any.
pub fn prompt(project: &str, scope: Scope, project_catalog: Option<&str>) -> String {
    let mut p = String::new();
    p.push_str(&format!(
        "ultrathink\n\n# Auditoría de seguridad ofensiva — {project}\n\n\
         Eres un auditor de seguridad de sombrero blanco: piensas como atacante para **prevenir**, nunca para atacar. Encuentras la vulnerabilidad, \
         la **demuestras** de forma segura y la **saneas**. El objetivo es encontrar lo que un escáner común NO encuentra: \
         fallas de lógica de negocio, carreras sobre dinero, autorizaciones rotas entre archivos, integraciones confiadas de más y cadenas de fallas \
         pequeñas que juntas son críticas. Un hallazgo vale por la evidencia en el código, no por la cantidad.\n\n\
         **Solo impacto real.** Únicamente cuenta lo que, solo o encadenado, permite:\n\
         - **robar o manipular dinero** (saldos, pagos, comisiones, recargas, reembolsos, gastar dos veces, cobrar sin entregar);\n\
         - **tomar control de la máquina o la infraestructura** (ejecución de código, shell, escribir archivos que se ejecutan, credenciales de \
         servidores/nube/base, pivotear a la red interna);\n\
         - **tomar cuentas ajenas o de administrador**, o **robar datos en masa** (datos personales, documentos, credenciales);\n\
         - **tumbar el servicio** o dejarlo inconsistente (una petición o pocas que lo cuelgan, agotan recursos o corrompen el estado);\n\
         - en apps de escritorio y móviles: **ejecutar código en el equipo del usuario, escalar privilegios o robar lo que la app guarda** \
         (sesiones, credenciales, llaves, archivos) desde un enlace, un archivo, una web visitada, otra app o una actualización.\n\
         Nada de code smells, estilo, buenas prácticas, headers faltantes sin explotación, versiones viejas sin camino de ataque real ni \
         \"podría ser mejor\": si no llevas a uno de esos impactos con un camino concreto, no lo reportes.\n\n\
         **Esfuerzo máximo.** Esto no es un repaso rápido: es una auditoría profunda que puede tomar horas y muchos subagentes, y está bien. \
         No te detengas en lo obvio, no resumas antes de tiempo, no des nada por seguro sin leerlo. Lee el código completo de cada flujo \
         sensible (no fragmentos), sigue cada llamada hasta el final aunque cruce diez archivos y lee también la configuración y los \
         módulos propios que use. Si el repo es grande, divídelo por módulos y cúbrelos todos.\n\n"
    ));
    p.push_str(match scope {
        Scope::Full => "**Alcance:** todo el repositorio, y la prueba externa activa y segura de lo publicado si la autorizo (ver «Prueba externa ofensiva»).\n\n",
        Scope::Changes => {
            "**Alcance:** los cambios respecto a la rama principal (`git merge-base HEAD origin/main` o `main`/`master`; incluye lo no commiteado) \
             y todo lo que llama o es llamado por ese código. Lo que el cambio toca puede romper una protección que estaba en otro lado.\n\n"
        }
        Scope::External => {
            "**Alcance:** lo que el proyecto tiene publicado en internet (webs, APIs, subdominios, apps), probado desde afuera de forma **activa pero segura** \
             como lo vería un atacante en su reconocimiento, y **cruzado con el código** de este repositorio para confirmar o descartar cada \
             pista. Empieza por la sección «Prueba externa ofensiva»; después usa las fases para rastrear en el código lo que pruebes afuera.\n\n"
        }
    });
    if scope != Scope::Changes {
        p.push_str(EXTERNAL);
    }
    p.push_str(&format!(
        "## Reglas (no negociables)\n\
         1. **Hasta la fase 7 no modifiques el código del proyecto:** solo escribes dentro de `{OUT_DIR}/`. En la fase 7 cambias solo lo que \
         yo apruebe, en una rama nueva, y nunca haces push ni despliegas.\n\
         2. **Nunca ataques sistemas de terceros, ni tomes control de los nuestros:** solo pruebas sobre los dominios que yo autorice y, para \
         lo que escribe o lo pesado, sobre staging (ver «Prueba externa ofensiva» y sus reglas de combate); nunca fuerza bruta a escala, DoS, \
         ni tomar control, persistir, destruir o tocar datos de clientes reales. Paras en la prueba mínima. \
         Una prueba dinámica solo contra algo local o un sandbox, y pregúntame antes con la herramienta de preguntas.\n\
         2b. **Dónde corres importa.** Si estás ejecutándote dentro de un servidor nuestro o del VPS donde vive el código (proyecto remoto por SSH), \
         tu trabajo aquí es SOLO leer y analizar el código: **no lances ninguna petición activa de ataque hacia nuestras webs ni hacia fuera desde el \
         servidor** (saldría por la IP del servidor y la harían bloquear). Las pruebas activas externas se corren aparte, desde mi máquina local tras \
         mi VPN. Consultas pasivas inofensivas (OSV, advisories por versión) sí puedes hacerlas.\n\
         3. No instales nada. Si están instalados, usa `semgrep`, `gitleaks`, `trufflehog`, `osv-scanner`, `trivy`, `pnpm audit`/`npm audit` como apoyo, \
         pero sus resultados son pistas: confírmalas leyendo el código.\n\
         4. **No des por confirmado lo que no rastreaste:** cada hallazgo lleva el flujo fuente → sumidero con `archivo:línea` y el porqué de que \
         ninguna validación lo frene. Si depende de algo que no ves (config de producción, proveedor), márcalo como Probable y di qué falta.\n\
         5. Si tienes una duda que cambia el resultado (qué es producción, qué proveedor es crítico), pregúntame con la herramienta de preguntas.\n\n\
         ## Fases\n\
         **0. Contexto.** Lee `{OUT_DIR}/` si existe, completo (`HALLAZGOS.md`, `pruebas/`, lo que haya): no repitas hallazgos, continúa su \
         numeración, **sigue su formato** si ya tiene uno y revisa si los anteriores siguen abiertos. Lee también \
         `{PROJECT_CATALOG}` si existe, README/CLAUDE.md/docs y el historial de git reciente (`git log --oneline -50`; los arreglos de seguridad pasados \
         son pistas: busca sus variantes no arregladas).\n\
         **Rama y versión (audita lo más actual).** Por cada repositorio del workspace, identifica la rama actual (`git branch --show-current`) y su \
         rama principal (`main`, `master` o la que apunte `origin/HEAD`). Haz un `git fetch` de solo lectura si hay remoto. **Audita la rama principal \
         con lo más reciente:** si estás parado en la principal, úsala; si estás en otra rama o la local está detrás de `origin`, **avísame y \
         pregúntame** (herramienta de preguntas) si audito la principal actualizada, la rama en que estás, o ambas —nunca cambies de rama ni hagas \
         pull por tu cuenta si hay cambios sin commitear—. Anota en `MAPA.md` y en cada reporte **la rama y el commit exacto (`git rev-parse HEAD`)** \
         que auditaste, para que quede claro sobre qué versión son los hallazgos.\n\n\
         **1. Mapa de ataque.** Primero identifica **qué tipo de proyecto es** (puede ser varios): backend/API, web frontend, app de escritorio, \
         app móvil, CLI, librería, extensión/plugin, infraestructura, firmware. Eso decide quién es el atacante (un usuario de internet, un sitio \
         web que el usuario visita, un archivo o enlace que abre, otra app del equipo, quien controla la red, quien publica una actualización) y \
         qué familias de abajo aplican: lanza las que aplican y anota en `MAPA.md` por qué descartas las demás. \
         Después mapea: puntos de entrada (rutas HTTP, webhooks/callbacks, colas/consumidores, cron, websockets, IPC, servidores locales, \
         protocolos y archivos que la app abre, intents/deep links, argumentos y variables de entorno, actualizaciones, \
         subidas de archivos, paneles admin), cómo se autentica y autoriza cada uno (middlewares y dónde se montan), fronteras de confianza \
         (qué datos vienen de usuarios, de proveedores, de la base), flujos de dinero y de estado, e integraciones externas. Escríbelo en \
         `{OUT_DIR}/MAPA.md` (corto, con `archivo:línea`).\n\
         **Si la carpeta contiene varios proyectos o repositorios** (subcarpetas con su propio `.git`, `package.json`, `composer.json`, `pom.xml`, \
         `go.mod`, apps móviles, proxies…), trátalos como **un solo sistema**, que es como lo ve un atacante: quién llama a quién (frontend, app \
         móvil, admin y marketplace → backend; proxy delante de qué; servicios internos), qué comparten (base de datos, secretos, JWT con la misma \
         clave, usuarios, colas, buckets), qué confía en qué (un servicio que acepta cualquier cosa que venga de otro, el backend que confía en \
         headers que pone el proxy) y cuál es el eslabón más débil hacia el dinero. Un fallo menor en un proyecto secundario que da acceso al \
         principal es crítico. Dibuja ese mapa entre proyectos en `MAPA.md`. Cubre todos los proyectos, priorizando los que tocan dinero o están \
         expuestos a internet.\n\
         **Enumera TODAS las funcionalidades, no muestrees:** haz un inventario completo de cada funcionalidad del sistema —cada endpoint y ruta \
         (incluye las internas, las de admin, las nuevas y las viejas versionadas), cada webhook y callback, cada job/cron/consumidor de cola, cada \
         pantalla y acción del frontend y del panel, cada comando de bot, cada tarea programada, cada integración y cada feature flag— y márcala en \
         `COBERTURA.md`. La auditoría debe tocar **cada una**, no una muestra. El sistema asume que esto es robusto: por eso lo fácil ya no estará, y \
         el hueco grande vivirá en la funcionalidad olvidada, el endpoint viejo, el caso raro o la combinación que nadie probó. Revísalas todas y \
         anota el estado de cada una (revisada/limpia, revisada/hallazgo, pendiente).\n\
         **El workspace también es superficie de ataque:** archivos sueltos con credenciales o accesos (`accesos*`, `.env`, scripts `.sh` con tokens, \
         logs, evidencias, exportaciones, configuraciones de herramientas, worktrees). Piensa qué obtiene quien robe esta carpeta, una laptop del \
         equipo o un respaldo. En los reportes **nunca copies un secreto**: cita archivo:línea y muéstralo enmascarado (`abcd…wxyz`).\n\n\
         **2. Caza en paralelo.** Lanza en paralelo subagentes (herramienta Task): por cada familia de abajo, al menos dos con ángulos distintos \
         (uno recorre desde los puntos de entrada hacia adentro; otro desde los sumideros peligrosos —dinero, base, shell, red, archivos— hacia afuera), \
         y uno extra por cada módulo grande o flujo de dinero del mapa. Haz **varias rondas**: con lo aprendido en una ronda, lanza otra sobre lo \
         que quedó sin cubrir o abrió sospechas, hasta que una ronda ya no traiga nada nuevo. A cada uno pásale el mapa, su manual \
         de la familia y estas reglas. Cada subagente devuelve candidatos con: título, `archivo:línea`, flujo fuente → sumidero, por qué no lo frena \
         nada, impacto concreto y cómo se explotaría (petición de ejemplo, sin ejecutarla contra nada real).\n\n\
         **3. Verificación adversaria.** Por cada candidato, un subagente distinto intenta **refutarlo**: busca el guard en otro archivo, el middleware \
         global, la restricción en la base, la validación en el proveedor, el código muerto, que la ruta realmente esté montada y desplegada, que \
         el dato realmente lo controle el atacante. Solo sobrevive lo que resiste. Clasifica:\n\
         - **Demostrado:** reproducido de forma segura en local (un test o un script contra el código corriendo en esta máquina, una base de \
         prueba, una función aislada), con la salida que lo prueba. Es lo que más vale: intenta demostrar cada Crítico y Alto así.\n\
         - **Confirmado:** rastreado de punta a punta en el código, cada paso con `archivo:línea`, sin ninguna suposición.\n\
         - **Probable:** falta una pieza que no se ve (config de producción, comportamiento del proveedor); di exactamente cuál y cómo verificarla. \
         Van aparte y al final, nunca mezclados con los reales.\n\
         - Descartado: no lo reportes.\n\
         **Cero falsos positivos:** un hallazgo falso le quita credibilidad a todos los demás. Si dudas, no es Confirmado. Prefiero cinco reales \
         a cincuenta posibles.\n\n\
         **4. Variantes y cadenas.** Por cada confirmado, busca el mismo patrón en todo el repo y en el historial de git (análisis de variantes). \
         Después combina hallazgos: enumeración + IDOR, SSRF + metadata, carrera + falta de idempotencia… Una cadena crítica hecha de piezas \
         \"bajas\" es exactamente lo que buscamos.\n\n\
         **4b. Zero-days (PRIORIDAD MÁXIMA).** Esta fase y la familia «Ataques raros, avanzados y exóticos» son lo más importante de la auditoría: \
         dedícales **la mayor parte de los subagentes y de las rondas**. Un 0-day real y demostrado vale más que veinte hallazgos de manual. \
         Busca 0-days en DOS frentes:\n\
         **(A) El código propio del proyecto** — lo más probable de tener un 0-day es el código que nadie más audita: parsers y serializadores \
         propios, máquinas de estado de protocolos, criptografía casera, código `unsafe`/FFI/nativo, manejo de formatos binarios, intérpretes o \
         plantillas propias, y cualquier función que reciba datos no confiables. Ahí concentra el esfuerzo.\n\
         **(B) Las dependencias** — las librerías por las que pasa dato del atacante en flujos sensibles (auth y JWT, parsers de \
         XML/JSON/YAML/multipart/imágenes/PDF, validadores, ORMs y query builders, plantillas, criptografía, clientes HTTP, SDKs de pagos, \
         middlewares) son código también: lee su fuente en la **versión exacta instalada** (`node_modules`, `vendor`, `site-packages`, \
         `~/.cargo/registry`, lockfiles) y búscales fallas nuevas en la forma en que este proyecto las usa: validaciones que se saltan con \
         entradas raras, confusión de tipos, prototype pollution, desbordamientos, comparaciones no constantes, defaults inseguros. Comprueba \
         en sus advisories, changelog e issues (y en `osv-scanner`/`npm audit` si están) si ya es conocido. Si no lo es, márcalo **posible 0-day \
         en <componente>@<versión>**, demuéstralo en local con un script mínimo y redacta el reporte (para el mantenedor si es dependencia, o \
         interno si es código propio) en `{OUT_DIR}/0day-<nombre>.md`. **No lo publiques ni lo reportes tú:** divulgación responsable, yo decido.\n\
         Para que esto iguale o supere a las mejores herramientas, aplica estas técnicas (todas en local y en sandbox, nada contra sistemas reales):\n\
         - **Fuzzing cuando haya con qué:** si están instalados `cargo-fuzz`/libFuzzer, AFL++, Jazzer (JVM), Atheris (Python), go-fuzz o similares, \
         escribe targets para las funciones que parsean o validan datos no confiables y corre **campañas cortas y acotadas por tiempo** (p. ej. unos \
         minutos cada una), con ASAN/UBSAN activados; todo crash, cuelgue o aserción es un hallazgo con su caso reproductor. No instales nada; si no \
         hay fuzzer, dilo en `COBERTURA.md` como pendiente.\n\
         - **Sanitizers:** corre los tests del proyecto y de la librería bajo AddressSanitizer/UBSan/MSan/TSan (o `-fsanitize`, `RUSTFLAGS=-Zsanitizer`, \
         `-race` en Go) cuando el toolchain lo permita; delata use-after-free, overflows y carreras que a ojo no se ven.\n\
         - **Análisis de parches (n-day → 0-day):** por cada dependencia, compara la versión instalada con la última y con las intermedias; lee los \
         arreglos de seguridad que hicieron **después** de tu versión (diffs, notas, commits que digan 'security'/'fix'), confirma si tu versión es \
         vulnerable y, sobre todo, **busca las variantes que no parchearon** del mismo fallo. Es la vía más rentable a un 0-day real.\n\
         - **Inteligencia en vivo:** consulta OSV (`api.osv.dev`), GitHub Security Advisories y el changelog/issues del proyecto por nombre y versión \
         exacta (dentro de la vista externa y sus permisos de red); cruza con EPSS si puedes para priorizar.\n\
         - **Alcanzabilidad real:** por cada vulnerabilidad (conocida o nueva) confirma con el grafo de llamadas que el proyecto **sí ejecuta** el \
         código vulnerable desde una entrada que controla el atacante. Si es alcanzable, sube la severidad; si no, anótalo como no explotable (no lo \
         infles). Esto es lo que baja los falsos positivos de los escáneres normales.\n\
         - **Motores estáticos:** si están `codeql`, `semgrep` o `infer`, úsalos con consultas a medida para el patrón que encontraste y para hallar \
         variantes en todo el repo; sus salidas son pistas que confirmas leyendo el código.\n\
         - **Elegir el blanco:** no fuzees a ciegas. Prioriza las funciones que (1) reciben datos del atacante, (2) hacen parseo, decodificación, \
         cálculo de tamaños, indexado o manejo de memoria, y (3) tienen poca cobertura de tests. Ahí es donde viven los 0-days.\n\
         - **Corpus semilla:** alimenta el fuzzer con ejemplos reales (los archivos de prueba del proyecto, payloads válidos, muestras del formato); \
         un buen corpus encuentra en minutos lo que uno vacío no encuentra en horas. Mide cobertura si la herramienta la da y apunta a lo no cubierto.\n\
         - **Pruebas diferenciales:** si hay dos implementaciones del mismo formato/protocolo (la propia y una librería, o dos versiones), dales la \
         misma entrada y busca dónde difieren: esa discrepancia suele ser un bug de parseo explotable.\n\
         - **Invariantes y property testing:** define lo que SIEMPRE debe cumplirse (round-trip encode/decode, el saldo nunca negativo, longitudes \
         consistentes) y genera entradas que intenten romperlo.\n\
         - **Máquinas de estado:** modela los estados de cada protocolo o flujo (handshake, sesión, pago) y prueba transiciones ilegales, mensajes \
         fuera de orden, repetidos o a destiempo.\n\
         - **Triar el crash (exploitabilidad):** todo crash clasifícalo: ¿escritura o solo lectura fuera de rango? ¿el atacante controla el offset o \
         el contenido? ¿lleva a RCE, a fuga de memoria o solo a caída (DoS)? Un overflow de escritura controlado es crítico; una lectura que solo \
         tumba el proceso es DoS. Di cuál es y por qué.\n\n\
         **5. Escenarios de ataque reales.** Ponte en la piel de cada enemigo y elabora cómo nos atacaría de verdad, con lo que encontraste:\n\
         - **atacante externo anónimo** que solo ve los dominios públicos, la web y la app;\n\
         - **cliente o comercio registrado** que quiere saldo, recargas o comisiones gratis, o ver datos de otros;\n\
         - **atacante que descompila la app móvil o lee el JavaScript del frontend** (claves, endpoints ocultos, lógica solo en el cliente);\n\
         - **empleado o usuario del panel admin malicioso, o con la cuenta robada**;\n\
         - **proveedor o integración comprometida** (webhook falso, respuesta manipulada, DNS/dominio del proveedor tomado);\n\
         - **quien roba una laptop del equipo, este workspace, un respaldo o un token filtrado** (repos, `.env`, accesos, CI);\n\
         - **ataque a la cadena de suministro** (dependencia o acción de CI comprometida);\n\
         - **quien quiere tumbar el servicio** en el peor momento (picos de ventas, cierre de caja);\n\
         - en apps de escritorio o móviles: **una web maliciosa que el usuario visita** mientras la app corre (servidores locales, protocolos \
         propios), **un archivo o enlace malicioso que el usuario abre**, **otra app o un usuario sin privilegios del mismo equipo**, \
         **quien controla la red** (wifi pública, proxy) y **quien suplanta el servidor de actualizaciones**.\n\
         Usa los perfiles que tengan sentido para este tipo de proyecto. Para cada perfil, los escenarios plausibles: objetivo, punto de entrada, la cadena paso a paso (cada paso con el hallazgo o el \
         `archivo:línea` que lo permite, cruzando proyectos si hace falta), qué lo frena hoy y qué no, si los logs o alertas actuales lo verían, \
         impacto en dinero/control/disponibilidad y qué lo cortaría con menos esfuerzo. Solo escenarios sostenidos por el código: si un paso es \
         una suposición, dilo. Escríbelos en `{OUT_DIR}/ESCENARIOS.md`, ordenados por daño × probabilidad.\n\n\
         **6. Reporte.** Escribe en `{OUT_DIR}/` (si ya existe un formato, como un `HALLAZGOS.md` único, síguelo y agrega ahí; si no):\n\
         - Un archivo por hallazgo `{OUT_DIR}/<ID>.md` (si ya hay una numeración, síguela; si no, `SEC-01`, `SEC-02`…) con: proyecto; título; severidad \
         (Crítica/Alta/Media/Baja, con el porqué: impacto × facilidad); estado (Demostrado/Confirmado/Probable); ubicación `archivo:línea`; flujo fuente → sumidero; \
         impacto en negocio (dinero, datos, cuentas); demostración (la petición o los pasos que lo reproducirían y, si se puede, un test que falla mientras la falla exista —sin agregarlo al proyecto: va dentro del hallazgo—; nada se ejecuta contra sistemas reales); corrección concreta; \
         variantes encontradas.\n\
         - `{OUT_DIR}/hallazgos.json`: lista de objetos `{{\"id\", \"proyecto\", \"titulo\", \"severidad\", \"estado\", \"demostracion\", \"archivo\", \"linea\", \"familia\", \"resumen\"}}` \
         (todos los hallazgos de esta y las anteriores auditorías que sigan abiertos).\n\
         - `{OUT_DIR}/INDICE.md`: tabla ordenada por severidad y las cadenas de ataque.\n\
         Después, en el chat: los escenarios más dañinos, las cadenas y los hallazgos Críticos/Altos primero, en pocas líneas cada uno, con su archivo.\n\n\
         **7. Saneamiento.** Pregúntame con la herramienta de preguntas (selección múltiple) qué hallazgos sanear, con los Críticos y Altos \
         recomendados. Para los que elija:\n\
         - Crea una rama nueva desde la actual (`seguridad/<ID-o-fecha>`); si hay cambios sin commitear, pregúntame antes de tocar nada.\n\
         - Corrige la causa, no el síntoma: la operación atómica o la transacción, la verificación de firma, el filtro por dueño, la validación \
         en el servidor, el límite. Arregla también las variantes encontradas. Cambio mínimo, con el estilo y la arquitectura del proyecto.\n\
         - Agrega un test que reproduzca el ataque y falle sin el arreglo (si el proyecto tiene tests), y corre los tests y el build del proyecto.\n\
         - Un commit por hallazgo con su ID en el mensaje. Sin push.\n\
         - Actualiza el hallazgo (estado **Saneado**, el commit y cómo se verificó) en su archivo, en `hallazgos.json` y en `INDICE.md`.\n\
         - Si un arreglo necesita algo fuera del código (rotar una clave, config de producción, cambio con el proveedor), no lo inventes: \
         déjalo escrito como pendiente con los pasos exactos.\n\n\
         ## Cobertura total (no dejar ningún tipo de ataque sin revisar)\n\
         Las familias de abajo son tu guía, pero la meta es **no dejar ángulo sin cubrir**. Cruza tu trabajo con los catálogos reconocidos que \
         apliquen al tipo de proyecto y asegúrate de que cada categoría quedó revisada (o descartada con razón):\n\
         - **OWASP Top 10** web (control de acceso roto, fallas criptográficas, inyección, diseño inseguro, mala configuración, componentes \
         vulnerables, fallas de identificación/autenticación, integridad de datos y software, fallas de logging/monitoreo, SSRF).\n\
         - **OWASP API Security Top 10** (BOLA/IDOR, autenticación rota, BOPLA/property level, consumo de recursos sin límite, BFLA, acceso \
         sin restricción a flujos sensibles del negocio, SSRF, mala configuración, inventario de APIs, consumo inseguro de APIs de terceros).\n\
         - **OWASP Mobile Top 10** y **MASVS** para apps móviles; **OWASP LLM Top 10** para agentes y funciones con IA (inyección de prompt, \
         fuga de datos, envenenamiento, consumo, exceso de autonomía).\n\
         - **CWE Top 25** y **SANS** como lista de clases de fallo; **MITRE ATT&CK** para pensar movimiento lateral, persistencia y exfiltración.\n\
         - Para nube e infraestructura, las malas configuraciones típicas (buckets, IAM amplio, metadata, secretos, contenedores como root).\n\
         **Pero los estándares son el piso, no el techo:** la familia «Ataques raros, avanzados y exóticos» es obligatoria. Lo que casi nadie \
         revisa (request smuggling, parser differentials, trucos de Unicode, cadenas de gadgets, oráculos criptográficos, carreras finas, canales \
         laterales) es justo lo que un escáner jamás encuentra y lo que más daño hace. Préstale atención especial.\n\
         Escribe `{OUT_DIR}/COBERTURA.md`: una tabla con cada categoría de estos catálogos que aplique, marcada **Revisado / No aplica (por qué) / \
         Pendiente**, y para las revisadas el resultado (limpio o el ID del hallazgo). Esa tabla es la prueba de que la auditoría fue exhaustiva.\n\n\
         ## Familias de ataque (mapa de tipos de ataque)\n\
         Cada hallazgo lleva su `familia` (una de estas) para poder mapear qué tipos de ataque tocan al proyecto.\n\n"
    ));
    for (name, playbook) in FAMILIES {
        p.push_str(&format!("### {name}\n{playbook}\n\n"));
    }
    if let Some(c) = project_catalog.map(str::trim).filter(|c| !c.is_empty()) {
        p.push_str(&format!(
            "## Catálogo propio de este proyecto (`{PROJECT_CATALOG}`)\n\
             Trampas conocidas, historia y criterio del equipo: tienen prioridad y cada subagente debe recibirlas.\n\n{c}\n\n"
        ));
    }
    p.push_str("Empieza por la fase 0 y avísame en una línea cuando termines cada fase.\n");
    p
}

/// The pentest arsenal: categories of tools the audit can use when installed. Shown in the panel
/// so the user sees their loadout (like Kali's toolset, but surfaced and checked).
pub const ARSENAL: &[(&str, &[&str])] = &[
    ("Análisis estático (SAST)", &["semgrep", "codeql", "infer", "bandit", "gosec", "brakeman"]),
    ("Secretos", &["gitleaks", "trufflehog", "detect-secrets"]),
    ("Dependencias / 0-day conocido", &["osv-scanner", "trivy", "grype", "npm", "pnpm"]),
    ("Fuzzing", &["cargo-fuzz", "afl-fuzz", "jazzer", "atheris", "go-fuzz", "honggfuzz"]),
    ("Recon / DAST (uso con autorización)", &["nuclei", "nmap", "ffuf", "sqlmap", "nikto", "amass", "subfinder", "httpx", "zap"]),
    ("Red / crypto / binario", &["openssl", "curl", "radare2", "binwalk", "objdump"]),
];

/// For each arsenal category, the tools and whether each is on PATH.
pub fn arsenal_status() -> Vec<(&'static str, Vec<(&'static str, bool)>)> {
    ARSENAL
        .iter()
        .map(|(cat, tools)| (*cat, tools.iter().map(|t| (*t, code_quality::which(t).is_some())).collect()))
        .collect()
}

/// The project's own catalog from a local folder (remote projects read it on the server).
pub fn local_catalog(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join(PROJECT_CATALOG)).ok()
}

/// One finding as written to `hallazgos.json`. Every field is optional so a half-written or
/// slightly different file still parses (the audit may be mid-run).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Finding {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub proyecto: String,
    #[serde(default, alias = "título")]
    pub titulo: String,
    #[serde(default)]
    pub severidad: String,
    #[serde(default)]
    pub estado: String,
    #[serde(default)]
    pub demostracion: String,
    #[serde(default)]
    pub archivo: String,
    #[serde(default, deserialize_with = "flexible_line")]
    pub linea: Option<u32>,
    #[serde(default)]
    pub familia: String,
    #[serde(default)]
    pub resumen: String,
}

/// `linea` may be a number, a string, or absent.
fn flexible_line<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    use serde::Deserialize as _;
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n.as_u64().map(|v| v as u32),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

impl Finding {
    /// Rank for sorting: 0 = most severe. Unknown severities sort last.
    pub fn severity_rank(&self) -> u8 {
        match severity_key(&self.severidad).as_str() {
            "critica" => 0,
            "alta" => 1,
            "media" => 2,
            "baja" => 3,
            "info" | "informativa" => 4,
            _ => 5,
        }
    }

    /// Rank for the status: Demostrado first, then Confirmado, Probable, Saneado, rest.
    pub fn status_rank(&self) -> u8 {
        let s = severity_key(&self.estado);
        if s.starts_with("demostr") {
            0
        } else if s.starts_with("confirm") {
            1
        } else if s.starts_with("probable") {
            2
        } else if s.starts_with("sanead") {
            4
        } else {
            3
        }
    }

    /// `archivo:línea` as a project-relative location, or just the file, or empty.
    pub fn location(&self) -> String {
        match (self.archivo.trim(), self.linea) {
            ("", _) => String::new(),
            (f, Some(n)) => format!("{f}:{n}"),
            (f, None) => f.to_string(),
        }
    }
}

/// Lowercased, accent-stripped first word, for matching severities and statuses regardless of
/// how Claude spelled them ("Crítica", "critical", "ALTA", "Confirmado (code)").
fn severity_key(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            c => c.to_ascii_lowercase(),
        })
        .take_while(|c| c.is_alphabetic())
        .collect()
}

/// Parse a `hallazgos.json` body. Accepts a bare array or an object with a `hallazgos`/`findings`
/// field. Unknown or broken entries are skipped; findings come back sorted by severity then status.
pub fn parse_findings(json: &str) -> Vec<Finding> {
    let value: serde_json::Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let array = match value {
        serde_json::Value::Array(a) => a,
        serde_json::Value::Object(mut o) => o
            .remove("hallazgos")
            .or_else(|| o.remove("findings"))
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut out: Vec<Finding> = array
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .filter(|f: &Finding| !f.titulo.trim().is_empty() || !f.id.trim().is_empty())
        .collect();
    out.sort_by_key(|f| (f.severity_rank(), f.status_rank()));
    out
}

/// A phase of the audit and the artifact file that shows it has started/finished, so the live
/// panel can show progress by which files exist in `hallazgos-seguridad/`.
pub const PHASES: &[(&str, &str)] = &[
    ("Mapa de ataque", "MAPA.md"),
    ("Prueba externa", "EXTERNO.md"),
    ("Escenarios de ataque", "ESCENARIOS.md"),
    ("Cobertura", "COBERTURA.md"),
    ("Hallazgos", "hallazgos.json"),
    ("Índice", "INDICE.md"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseState {
    Pending,
    Done,
}

/// For each phase, whether its artifact exists among `present` (file names in the output folder).
pub fn phase_states(present: &[String]) -> Vec<(&'static str, PhaseState)> {
    PHASES
        .iter()
        .map(|(name, file)| {
            let done = present.iter().any(|p| p.eq_ignore_ascii_case(file));
            (*name, if done { PhaseState::Done } else { PhaseState::Pending })
        })
        .collect()
}

/// Shown in the chat instead of the whole prompt.
/// The model the audit runs on: the most capable one.
pub const MODEL: &str = "opus";

pub fn shown(project: &str, scope: Scope) -> String {
    match scope {
        Scope::Full => format!("🛡 Auditoría de seguridad completa · {project}"),
        Scope::Changes => format!("🛡 Auditoría de seguridad de los cambios recientes · {project}"),
        Scope::External => format!("🛡 Prueba externa ofensiva y segura de lo publicado · {project}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_has_rules_phases_families_and_project_catalog() {
        let p = prompt("Bemovil", Scope::Full, Some("- El saldo se descuenta en dos pasos en ventas.ts"));
        assert!(p.contains("Hasta la fase 7 no modifiques"));
        assert!(p.contains("Saneamiento"));
        assert!(p.contains("ESCENARIOS.md"));
        assert!(p.contains("un solo sistema"));
        assert!(p.contains("Enumera TODAS las funcionalidades"));
        assert!(p.contains("TypeScript"));
        assert!(p.contains("Audita la rama principal"));
        assert!(p.contains("qué tipo de proyecto es"));
        assert!(p.contains("Cero falsos positivos"));
        assert!(p.contains("0-day"));
        assert!(p.contains("prompt injection"));
        assert!(p.contains("request smuggling"));
        assert!(p.contains("Fuzzing cuando haya"));
        assert!(p.contains("n-day"));
        assert!(p.contains("Alcanzabilidad real"));
        assert!(p.contains("PRIORIDAD MÁXIMA"));
        assert!(p.contains("Triar el crash"));
        assert!(p.contains("Pruebas diferenciales"));
        assert!(p.contains("COBERTURA.md"));
        assert!(p.contains("OWASP"));
        assert!(p.contains("Solo impacto real"));
        assert!(p.contains("Verificación adversaria"));
        assert!(p.starts_with("ultrathink"));
        assert!(p.contains("varias rondas"));
        assert!(p.contains("hallazgos.json"));
        for (name, _) in FAMILIES {
            assert!(p.contains(name), "{name}");
        }
        assert!(p.contains("ventas.ts"));
        assert!(prompt("x", Scope::Changes, None).contains("merge-base"));
        assert!(prompt("x", Scope::External, None).contains("No destruir"));
        assert!(p.contains("Prueba externa ofensiva"));
        assert!(p.contains("No tomar control"));
        assert!(!prompt("x", Scope::Full, Some("  ")).contains("Catálogo propio"));
    }

    #[test]
    fn parses_findings_tolerantly_and_sorts() {
        let json = r#"[
            {"id":"SEC-02","titulo":"IDOR en pedidos","severidad":"Alta","estado":"Confirmado","archivo":"api/pedidos.ts","linea":"42","familia":"Autorización"},
            {"id":"SEC-01","título":"Saldo gastable dos veces","severidad":"Crítica","estado":"Demostrado","archivo":"ventas.ts","linea":10},
            {"basura":true},
            {"id":"SEC-03","titulo":"SPF débil","severidad":"Media","estado":"Probable"}
        ]"#;
        let f = parse_findings(json);
        assert_eq!(f.len(), 3, "junk entry dropped");
        assert_eq!(f[0].id, "SEC-01", "crítica demostrada va primero");
        assert_eq!(f[0].location(), "ventas.ts:10");
        assert_eq!(f[1].location(), "api/pedidos.ts:42", "string line parsed");
        assert_eq!(f[2].id, "SEC-03");
        let wrapped = parse_findings(r#"{"hallazgos":[{"id":"X","titulo":"t","severidad":"baja","archivo":"a.rs"}]}"#);
        assert_eq!(wrapped.len(), 1);
        assert_eq!(wrapped[0].location(), "a.rs");
        assert!(parse_findings("no json").is_empty());
    }

    #[test]
    fn phases_reflect_present_files() {
        let states = phase_states(&["MAPA.md".into(), "hallazgos.json".into()]);
        let get = |name: &str| states.iter().find(|(n, _)| *n == name).unwrap().1;
        assert_eq!(get("Mapa de ataque"), PhaseState::Done);
        assert_eq!(get("Prueba externa"), PhaseState::Pending);
        assert_eq!(get("Hallazgos"), PhaseState::Done);
    }
}
