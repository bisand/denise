import { site, docPages, crates, downloads, downloadUrl, version, tree } from '$lib/site';
import { programs, more } from '$lib/showcase';

export const prerender = true;

const ORIGIN = 'https://deniseui.eu';
const meta = import.meta.glob<{ description: string }>('$lib/docs/*.md', { eager: true, import: 'metadata' });
const link = (url: string) => (url.startsWith('http') ? url : tree(url));

export function GET() {
	const body = `# ${site.name}

> ${site.description}

${site.name} is a direct-rendering UI toolkit in Rust. The same widget tree runs as a native window on Windows, macOS and Linux, inside another application, or straight to DRM/KMS or the framebuffer on embedded Linux with no desktop. Only damaged rectangles are repainted, and the core crates are no_std. Alpymist, a Linux distribution, builds all of its own apps on it. Latest release: ${version}. Minimum Rust: ${site.msrv}.

## Docs

${docPages.map((d) => `- [${d.title}](${ORIGIN}/docs/${d.slug}/): ${meta[`/src/lib/docs/${d.slug}.md`]?.description ?? d.group}`).join('\n')}
- [API reference on docs.rs](${site.docsrs})
- [Widgets](${ORIGIN}/widgets/): the widgets and what the tree owns
- [Live demo](${ORIGIN}/demo/): the toolkit compiled to WebAssembly

## Crates

${crates.map((c) => `- [${c.name}](https://crates.io/crates/${c.name}) (${c.runs}): ${c.what}`).join('\n')}

## Showcase

${programs.map((p) => `- [${p.name}](${link(p.source)}): ${p.what}`).join('\n')}
${more.map((m) => `- [${m.name}](${link(m.path)}): ${m.what}`).join('\n')}

More: ${ORIGIN}/showcase/

## Designer download

The visual form designer for .dform files, itself a ${site.name} application: ${ORIGIN}/designer/

${downloads.map((d) => `- [${d.os}, ${d.detail}](${downloadUrl(d.file)})`).join('\n')}

## Links

- [crates.io](${site.crates})
- [docs.rs](${site.docsrs})
- [Source on GitHub](${site.github})
- [Releases](${site.releases})
- [License](${site.license})
- Published by BogenTech AS: https://www.bogentech.no
`;
	return new Response(body, { headers: { 'content-type': 'text/plain; charset=utf-8' } });
}
