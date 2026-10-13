# CLAUDE.md

Instructions pour les futures sessions Claude Code travaillant sur `code-explorer-chat`.

## Project Overview

Web app de chat IA = front-end React qui consomme un backend `code-explorer-mcp` (Rust)
via JSON-RPC 2.0 sur HTTP. Conçu pour être déployé chez des clients example.invalid.
Interface MIT ; le moteur Rust reste BUSL-1.1. Ne pas présenter l’ensemble comme MIT.

**Statut courant : V1** — client réel, pont Rust `serve-chat`, SSE et fournisseurs configurés côté serveur.
Le README décrit le démarrage, le contrat HTTP et les limites de sécurité.

## Stack

- Vite 8 + React 19 + TypeScript strict (`"strict": true` + `erasableSyntaxOnly` + `noUnusedLocals/Parameters`)
- Tailwind CSS v4 (via `@tailwindcss/vite`, pas de `tailwind.config.js`)
- Zustand + persist (localStorage)
- react-markdown + remark-gfm (Shiki prévu V2)
- lucide-react (icônes)

## Build / Dev

```bash
npm run dev      # http://localhost:5176
npm run build    # tsc -b && vite build (vérifie types + bundle)
npm run lint
```

## Conventions

- **Pas de classes CSS custom** sauf cas particulier — tout en Tailwind.
- **Pas de `tailwind.config.js`** : Tailwind v4 lit `@theme` directives dans le CSS si
  besoin de customisation. Utiliser les variables du thème existant.
- **TypeScript strict** : `erasableSyntaxOnly` interdit les *parameter properties*
  (`constructor(private foo: string)`). Utiliser `readonly foo: string;` + assignment.
- **Tests Vitest** pour la logique réelle : `npm test`.
- **Naming** : composants PascalCase, hooks `use-foo.ts`, stores `foo-store.ts`.
- **Imports** : pas d'alias `@/` configuré, paths relatifs.

## Architecture en 1 minute

- `src/App.tsx` → `ChatPanel` qui assemble `ChatSidebar` + `ChatMessages` + `ChatInput`
- `useChat()` hook = entrée unique pour `sendMessage(content)` — gère le flag
  `isStreaming` et appelle `mcpClient.chatStream()`.
- `useChatStore` = Zustand persist, source de vérité pour `sessions[]` +
  `currentSessionId` + `isStreaming`. Exposé via `useChatStore((s) => ...)`.
- `mcp-client.ts` = wrapper. **V1 : fetch authentifié, SSE réel**. V1 : JSON-RPC 2.0 et SSE vers `code-explorer serve-chat` ;
  `AccessGate` garde le jeton en mémoire, `ServerSettings` ne manipule aucune clé de modèle.

## Roadmap (extraite du README)

V1 livrée : backend réel + streaming + config des modèles + tool_calls inline.
V2 : palette prompts, Shiki+Mermaid, fork/pin sessions.
Suites : Docker, authentification multi-utilisateur, installation du service.

## Liens utiles

- Backend : [code-explorer-mcp](../crates/code-explorer-mcp/)
- Pont V1 : [transport/chat.rs](../crates/code-explorer-mcp/src/transport/chat.rs)
- Démarrage, protocole et sécurité : [README](README.md)

## Gotchas connus

- **Tailwind v4** : on ne peut pas utiliser `@apply` sans déclarer un layer. Pour
  réutiliser des combinaisons de classes, préfère un composant React.
- **Zustand persist + StrictMode** : 2 renders au boot — vérifier que les actions
  sont idempotentes.
- **`erasableSyntaxOnly`** : pas de `enum`, pas de parameter properties, pas
  d'`namespace`. Utiliser `const obj = {...} as const` ou union types.
