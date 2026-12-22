// For the tests only. The fixtures name files as `/Users/me/...`; on Windows the engine hands a
// mocked `fs.read` that path with a drive and `\` (`D:\Users\me\...`). This reads it back.
export const fixturePath = (path: string): string => path.replace(/^[A-Za-z]:(?=[\\/])/, '').replace(/\\/g, '/')
