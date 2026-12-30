// Read only the UI settings owned by the old manager. Never enumerate storage.
(() => {
  if (window.top !== window || !document.querySelector('meta[name="oc2-native-profile"]')) return null
  function read(key) {
    try { return localStorage.getItem(key) } catch { return null }
  }
  function items(key, limit) {
    try {
      const text = read(key)
      if (!text || text.length > 256 * 1024) return []
      const value = JSON.parse(text)
      return Array.isArray(value) ? value.slice(0, limit) : []
    } catch { return [] }
  }
  return {
    locale: read('oc2-locale'),
    mode: read('oc2-theme-mode'),
    accent: read('oc2-theme-accent'),
    publish_provider: read('oc2-map-publish-provider'),
    names: items('oc2-colorful-name-history', 20),
    read_announcements: items('oc2-announcement-read-ids', 200),
    sort_modes: [read('oc2-online-sort-mods-v2'), read('oc2-online-sort-maps-v2')],
  }
})()
