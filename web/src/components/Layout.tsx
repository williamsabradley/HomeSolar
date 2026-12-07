import { useEffect, useState, type ReactNode } from 'react';
import { NavLink, useLocation } from 'react-router-dom';
import { useAuth } from '../api/auth';
import { api } from '../api/client';
import { useAsync } from '../api/hooks';
import FaultBanner from './FaultBanner';

const NAV = [
  { to: '/', label: 'Live', end: true },
  { to: '/dashboards', label: 'Dashboards' },
  { to: '/trends', label: 'Trends' },
  { to: '/reports', label: 'Energy', end: true },
  { to: '/reports/daynight', label: 'Day vs night', sub: true },
  { to: '/forecast', label: 'Forecast' },
  { to: '/costs', label: 'Costs' },
  { to: '/events', label: 'Events' },
  { to: '/virtual', label: 'Virtual tags' },
  { to: '/storage', label: 'Storage' },
  { to: '/settings', label: 'Settings' },
];

export default function Layout({ children }: { children: ReactNode }) {
  const { user, logout } = useAuth();
  // Phones: the nav collapses behind a top bar (menu toggle + always-visible Log out).
  const [menuOpen, setMenuOpen] = useState(false);
  const { pathname } = useLocation();
  useEffect(() => setMenuOpen(false), [pathname]);
  // The open phone menu is a full-screen sheet: freeze the page behind it; Escape closes it.
  useEffect(() => {
    if (!menuOpen) return;
    document.body.classList.add('menu-open');
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setMenuOpen(false);
    window.addEventListener('keydown', onKey);
    return () => {
      document.body.classList.remove('menu-open');
      window.removeEventListener('keydown', onKey);
    };
  }, [menuOpen]);
  const doLogout = async () => {
    await logout();
    // Full reload so no cached page state survives the session.
    window.location.assign('/login');
  };
  const { data: dashboards, reload } = useAsync(() => api.dashboards(), [], 60_000);
  // Dashboard pages fire this after creating, renaming, reordering or deleting dashboards.
  useEffect(() => {
    window.addEventListener('hs:dashboards-changed', reload);
    return () => window.removeEventListener('hs:dashboards-changed', reload);
  }, [reload]);
  return (
    <div className="app">
      <header className="topbar">
        <button className="menu-toggle" aria-label="Menu" aria-expanded={menuOpen} onClick={() => setMenuOpen((o) => !o)}>
          {menuOpen ? '✕' : '☰'}
        </button>
        <div className="brand">☀ HomeSolar</div>
        <button className="logout" onClick={doLogout}>
          Log out
        </button>
      </header>
      <aside className={menuOpen ? 'sidebar open' : 'sidebar'}>
        <div className="brand">☀ HomeSolar</div>
        <nav>
          {NAV.map((n) => (
            <NavLink key={n.to} to={n.to} end={n.end} className={n.sub ? 'sub' : undefined}>
              {n.label}
            </NavLink>
          ))}
          {dashboards && dashboards.length > 0 && <div className="nav-section">Pages</div>}
          {dashboards?.map((d) => (
            <NavLink key={d.id} to={`/d/${d.slug}`} className="sub">
              {d.title}
            </NavLink>
          ))}
        </nav>
        <div className="sidebar-foot">
          <span className="muted">{user}</span>
          <button className="logout" onClick={doLogout}>
            Log out
          </button>
        </div>
      </aside>
      <main className="content">
        {/* Unit 10 renders a fault banner here. */}
        <div id="banner-slot">
          <FaultBanner />
        </div>
        {children}
      </main>
    </div>
  );
}
