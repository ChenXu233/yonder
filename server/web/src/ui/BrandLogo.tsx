import { useT } from '../i18n/react';

export function BrandLogo({ height = 22 }: { height?: number }) {
  return (
    <span className="brand-logo" style={{ fontSize: height }} role="img" aria-label="Yonder · 彼方">
      <img src="favicon.svg" width={height} height={height} alt="" />
      Yonder
    </span>
  );
}

export function SourceLink() {
  const { basedOn, source } = useT().auth;
  return (
    <div className="small muted">
      {basedOn} ·{' '}
      <a href="https://cnb.cool/ChenXu233/farwing" target="_blank" rel="noreferrer">
        {source}
      </a>
    </div>
  );
}
