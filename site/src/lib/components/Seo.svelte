<script lang="ts">
	import { page } from '$app/state';
	import { site, version, downloadUrl, downloads } from '$lib/site';

	let { title = '', description = site.description }: { title?: string; description?: string } = $props();
	const full = $derived(title ? `${title} · ${site.name}` : `${site.name} · ${site.tagline}`);
	// Social cards and canonical links need an absolute URL.
	const origin = 'https://deniseui.eu';
	const url = $derived(`${origin}${page.url.pathname}`);

	// Only the front page describes the product; the other pages are about it.
	const jsonld = $derived(
		title
			? ''
			: JSON.stringify({
					'@context': 'https://schema.org',
					'@type': 'SoftwareApplication',
					name: site.name,
					description: site.description,
					url: `${origin}/`,
					image: `${origin}/og.png`,
					applicationCategory: 'DeveloperApplication',
					operatingSystem: 'Windows, macOS, Linux',
					programmingLanguage: 'Rust',
					softwareVersion: version,
					license: site.license,
					downloadUrl: downloads.map((d) => downloadUrl(d.file)),
					offers: { '@type': 'Offer', price: '0', priceCurrency: 'EUR' },
					sameAs: [site.github, site.crates, site.docsrs],
					publisher: {
						'@type': 'Organization',
						'@id': 'https://www.bogentech.no/#org',
						name: 'BogenTech AS',
						url: 'https://www.bogentech.no'
					}
				}).replaceAll('<', '\\u003c')
	);
</script>

<svelte:head>
	<title>{full}</title>
	<meta name="description" content={description} />
	<link rel="canonical" href={url} />
	<meta property="og:type" content="website" />
	<meta property="og:site_name" content={site.name} />
	<meta property="og:title" content={full} />
	<meta property="og:description" content={description} />
	<meta property="og:url" content={url} />
	<meta property="og:image" content="{origin}/og.png" />
	<meta name="twitter:card" content="summary_large_image" />
	{#if jsonld}
		{@html `<script type="application/ld+json">${jsonld}</script>`}
	{/if}
</svelte:head>
