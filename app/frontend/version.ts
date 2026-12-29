// Display only. Update checks and downloads use the original version.
export function versionLabel(version:string){
  const match=/^([1-9]\d)\.([1-9]\d{2,3})\.([1-9]\d*)$/.exec(version)
  if(!match)return version
  const [,yy,md,build]=match
  const year=2000+Number(yy),month=md.slice(0,-2).padStart(2,'0'),day=md.slice(-2)
  const lastDay=new Date(Date.UTC(year,Number(month),0)).getUTCDate()
  if(Number(month)>12||Number(day)<1||Number(day)>lastDay||Number(build)>65535)return version
  return [year,month,day,build].join('.')
}
